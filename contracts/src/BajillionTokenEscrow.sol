// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {IValidityVerifier} from "./IValidityVerifier.sol";

interface IERC20 {
    function balanceOf(address account) external view returns (uint256);
    function transfer(address recipient, uint256 amount) external returns (bool);
    function transferFrom(address sender, address recipient, uint256 amount) external returns (bool);
}

contract BajillionTokenEscrow {
    error InvalidToken();
    error InexactTransfer();
    error ReentrantTransfer();
    error NotOwner();
    error InvalidVerifier();
    error ZeroAmount();
    error InvalidEpoch();
    error InvalidClaimRoot();
    error InsufficientEscrow();
    error InvalidClose();
    error UnknownEpoch();
    error AlreadyClaimed();
    error ExceedsEpochRemaining();
    error InvalidProof();
    error InvalidPublisher();
    error PayoutFailed();
    error LengthMismatch();
    error Halted();
    error ContractHalted();
    error InvalidChallenge();
    error InvalidPayer();
    error DuplicatePayer();
    error InvalidWithdrawal();
    error ForcedExitReady();

    struct CloseDeltas {
        address[] payers;
        uint256[] debits;
        address[] withdrawPayers;
        uint256[] withdrawAmounts;
    }

    struct SoftWithdraw {
        uint256 amount;
        uint64 requestedAtEpoch;
        uint256 requestedAtTimestamp;
    }

    event Deposited(address indexed depositor, address indexed payer, uint256 amount);
    event SoftWithdrawRequested(address indexed payer, uint256 amount);
    event WithdrawalReserved(address indexed payer, uint256 amount);
    event WithdrawalClaimed(address indexed payer, uint256 amount);
    event ForcedWithdrawRequested(address indexed payer, uint256 requestedAt);
    event ForcedWithdrawExecuted(address indexed payer, uint256 amount);
    event VerifierUpdated(address indexed verifier);
    event EpochClosed(uint64 indexed epoch, bytes32 claimRoot, bytes32 matrixRoot, uint256 totalPayout);
    event PayoutClaimed(uint64 indexed epoch, address indexed publisher, uint256 amount);
    event ContractHaltedByChallenge(uint64 indexed epoch, bytes32 indexed proofHash);

    address public immutable owner;
    IValidityVerifier public verifier;
    uint64 public lastEpoch;
    IERC20 public immutable token;
    bool private transferring;
    mapping(address => uint256) public payerEscrow;
    uint256 public totalPayerEscrow;
    mapping(address => SoftWithdraw) public softWithdrawals;
    mapping(address => uint256) public claimableWithdrawals;
    mapping(address => uint256) public forcedWithdrawRequestedAt;
    uint64 public immutable forcedWithdrawDelay;
    mapping(uint64 => bytes32) public epochClaimRoots;
    mapping(uint64 => bytes32) public epochMatrixRoots;
    mapping(uint64 => uint256) public epochRemaining;
    mapping(uint64 => mapping(address => bool)) public claimed;
    bool public halted;
    bytes32 public haltProofHash;
    uint64 public haltedAtEpoch;

    constructor(address initialVerifier, uint64 forcedWithdrawDelay_, address token_) {
        if (token_ == address(0)) revert InvalidToken();
        token = IERC20(token_);
        if (forcedWithdrawDelay_ == 0) revert InvalidWithdrawal();
        owner = msg.sender;
        forcedWithdrawDelay = forcedWithdrawDelay_;
        _setVerifier(initialVerifier);
    }

    modifier onlyOwner() {
        if (msg.sender != owner) revert NotOwner();
        _;
    }

    modifier tokenTransfer() {
        if (transferring) revert ReentrantTransfer();
        transferring = true;
        _;
        transferring = false;
    }

    function deposit(uint256 amount) external tokenTransfer {
        _depositFor(msg.sender, amount);
    }

    function depositFor(address payer, uint256 amount) external tokenTransfer {
        _depositFor(payer, amount);
    }

    function _depositFor(address payer, uint256 amount) private {
        if (halted) revert ContractHalted();
        if (payer == address(0)) revert InvalidPayer();
        if (amount == 0) revert ZeroAmount();
        uint256 beforeBalance = token.balanceOf(address(this));
        payerEscrow[payer] += amount;
        totalPayerEscrow += amount;
        _transfer(abi.encodeCall(IERC20.transferFrom, (msg.sender, address(this), amount)));
        if (token.balanceOf(address(this)) != beforeBalance + amount) revert InexactTransfer();
        emit Deposited(msg.sender, payer, amount);
    }

    function unallocatedEscrow() external view returns (uint256) {
        return totalPayerEscrow;
    }

    function requestSoftWithdraw(uint256 amount) external {
        if (halted) revert ContractHalted();
        if (
            amount == 0 || amount > payerEscrow[msg.sender] || softWithdrawals[msg.sender].amount != 0
                || forcedWithdrawRequestedAt[msg.sender] != 0
        ) revert InvalidWithdrawal();
        softWithdrawals[msg.sender] = SoftWithdraw(amount, lastEpoch, block.timestamp);
        emit SoftWithdrawRequested(msg.sender, amount);
    }

    function claimWithdrawal() external tokenTransfer {
        uint256 amount = claimableWithdrawals[msg.sender];
        if (amount == 0) revert ZeroAmount();
        delete claimableWithdrawals[msg.sender];
        _pay(payable(msg.sender), amount);
        emit WithdrawalClaimed(msg.sender, amount);
    }

    function requestForcedWithdraw() external {
        if (payerEscrow[msg.sender] == 0 || forcedWithdrawRequestedAt[msg.sender] != 0) {
            revert InvalidWithdrawal();
        }
        forcedWithdrawRequestedAt[msg.sender] = block.timestamp;
        emit ForcedWithdrawRequested(msg.sender, block.timestamp);
    }

    function executeForcedWithdraw() external tokenTransfer {
        if (!halted && !_forcedExitReady(msg.sender)) revert InvalidWithdrawal();
        uint256 amount = payerEscrow[msg.sender];
        delete payerEscrow[msg.sender];
        delete softWithdrawals[msg.sender];
        delete forcedWithdrawRequestedAt[msg.sender];
        totalPayerEscrow -= amount;
        if (amount != 0) _pay(payable(msg.sender), amount);
        emit ForcedWithdrawExecuted(msg.sender, amount);
    }

    function _forcedExitReady(address payer) private view returns (bool) {
        uint256 requestedAt = forcedWithdrawRequestedAt[payer];
        return requestedAt != 0 && block.timestamp >= requestedAt + forcedWithdrawDelay;
    }

    function setVerifier(address newVerifier) external onlyOwner {
        _setVerifier(newVerifier);
    }

    function closeEpoch(
        uint64 epoch,
        bytes32 claimRoot,
        bytes32 matrixRoot,
        uint256 totalPayout,
        CloseDeltas calldata deltas,
        bytes calldata verifierProof
    ) external {
        if (halted) revert Halted();
        if (uint256(epoch) != uint256(lastEpoch) + 1) revert InvalidEpoch();
        if (claimRoot == bytes32(0)) revert InvalidClaimRoot();
        if (totalPayout == 0) revert ZeroAmount();
        if (totalPayout > totalPayerEscrow) revert InsufficientEscrow();
        if (!verifier.verifyClose(
                msg.sender,
                epoch,
                claimRoot,
                matrixRoot,
                totalPayout,
                keccak256(abi.encode(deltas.payers, deltas.debits)),
                keccak256(abi.encode(deltas.withdrawPayers, deltas.withdrawAmounts)),
                verifierProof
            )) {
            revert InvalidClose();
        }

        lastEpoch = epoch;
        _applyDebits(deltas.payers, deltas.debits, totalPayout);
        _reserveWithdrawals(deltas.withdrawPayers, deltas.withdrawAmounts);
        epochClaimRoots[epoch] = claimRoot;
        epochMatrixRoots[epoch] = matrixRoot;
        epochRemaining[epoch] = totalPayout;
        emit EpochClosed(epoch, claimRoot, matrixRoot, totalPayout);
    }

    function _checkPayer(address[] calldata payers, uint256 i) private view {
        if (payers[i] == address(0)) revert InvalidPayer();
        if (_forcedExitReady(payers[i])) revert ForcedExitReady();
        for (uint256 j; j < i; ++j) {
            if (payers[j] == payers[i]) revert DuplicatePayer();
        }
    }

    function _applyDebits(address[] calldata payers, uint256[] calldata amounts, uint256 totalPayout) private {
        if (payers.length != amounts.length) revert LengthMismatch();
        uint256 total;
        for (uint256 i; i < payers.length; ++i) {
            _checkPayer(payers, i);
            uint256 amount = amounts[i];
            if (amount == 0) revert ZeroAmount();
            if (amount > payerEscrow[payers[i]]) revert InsufficientEscrow();
            payerEscrow[payers[i]] -= amount;
            total += amount;
        }
        if (total != totalPayout) revert InvalidClose();
        totalPayerEscrow -= total;
    }

    function _reserveWithdrawals(address[] calldata payers, uint256[] calldata amounts) private {
        if (payers.length != amounts.length) revert LengthMismatch();
        for (uint256 i; i < payers.length; ++i) {
            _checkPayer(payers, i);
            address payer = payers[i];
            uint256 amount = amounts[i];
            SoftWithdraw storage request = softWithdrawals[payer];
            if (amount == 0 || amount > request.amount || amount > payerEscrow[payer]) revert InvalidWithdrawal();
            delete softWithdrawals[payer];
            payerEscrow[payer] -= amount;
            totalPayerEscrow -= amount;
            claimableWithdrawals[payer] += amount;
            emit WithdrawalReserved(payer, amount);
        }
    }

    function haltWithChallenge(uint64 epoch, bytes32 proofHash, bytes calldata verifierProof) external {
        if (halted) revert Halted();
        if (epoch == 0 || epoch > lastEpoch || proofHash == bytes32(0)) revert InvalidChallenge();
        if (msg.sender != owner) {
            try verifier.verifyChallenge(msg.sender, epoch, proofHash, verifierProof) returns (
                bool authorized
            ) {
                if (!authorized) revert InvalidChallenge();
            } catch {
                revert InvalidChallenge();
            }
        }
        halted = true;
        haltProofHash = proofHash;
        haltedAtEpoch = epoch;
        emit ContractHaltedByChallenge(epoch, proofHash);
    }

    function claim(uint64 epoch, address payable publisher, uint256 amount, bytes32[] calldata proof) external tokenTransfer {
        _claim(epoch, publisher, amount, proof);
    }

    function claimBatch(
        uint64 epoch,
        address payable[] calldata publishers,
        uint256[] calldata amounts,
        bytes32[][] calldata proofs
    ) external tokenTransfer {
        if (publishers.length != amounts.length || publishers.length != proofs.length) {
            revert LengthMismatch();
        }
        for (uint256 i = 0; i < publishers.length; ++i) {
            _claim(epoch, publishers[i], amounts[i], proofs[i]);
        }
    }

    function _setVerifier(address newVerifier) private {
        if (newVerifier.code.length == 0) revert InvalidVerifier();
        verifier = IValidityVerifier(newVerifier);
        emit VerifierUpdated(newVerifier);
    }

    function _claim(uint64 epoch, address payable publisher, uint256 amount, bytes32[] calldata proof) private {
        bytes32 root = epochClaimRoots[epoch];
        if (root == bytes32(0)) revert UnknownEpoch();
        if (publisher == address(0)) revert InvalidPublisher();
        if (claimed[epoch][publisher]) revert AlreadyClaimed();
        if (amount == 0) revert ZeroAmount();
        if (amount > epochRemaining[epoch]) revert ExceedsEpochRemaining();

        bytes32 hash =
            keccak256(bytes.concat(keccak256(abi.encode(block.chainid, address(this), epoch, publisher, amount))));
        for (uint256 i = 0; i < proof.length; ++i) {
            bytes32 sibling = proof[i];
            hash = hash < sibling
                ? keccak256(abi.encodePacked(hash, sibling))
                : keccak256(abi.encodePacked(sibling, hash));
        }
        if (hash != root) revert InvalidProof();

        claimed[epoch][publisher] = true;
        epochRemaining[epoch] -= amount;
        _pay(publisher, amount);
        emit PayoutClaimed(epoch, publisher, amount);
    }

    function _pay(address recipient, uint256 amount) private {
        uint256 beforeBalance = token.balanceOf(address(this));
        uint256 beforeRecipient = token.balanceOf(recipient);
        _transfer(abi.encodeCall(IERC20.transfer, (recipient, amount)));
        if (token.balanceOf(address(this)) != beforeBalance - amount
            || token.balanceOf(recipient) != beforeRecipient + amount) revert InexactTransfer();
    }

    function _transfer(bytes memory data) private {
        (bool ok, bytes memory result) = address(token).call(data);
        if (!ok || (result.length != 0 && (result.length != 32 || !abi.decode(result, (bool))))) {
            revert PayoutFailed();
        }
    }
}
