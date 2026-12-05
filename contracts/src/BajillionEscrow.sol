// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {IValidityVerifier} from "./IValidityVerifier.sol";

interface IChallengeVerifier {
    function verifyChallenge(uint64 epoch, bytes32 proofHash, bytes calldata verifierProof) external view returns (bool);
}

contract BajillionEscrow {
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

    event Deposited(address indexed depositor, uint256 amount);
    event VerifierUpdated(address indexed verifier);
    event EpochClosed(uint64 indexed epoch, bytes32 claimRoot, bytes32 matrixRoot, uint256 totalPayout);
    event PayoutClaimed(uint64 indexed epoch, address indexed publisher, uint256 amount);
    event EscrowHalted(uint64 indexed epoch, bytes32 indexed proofHash);

    address public immutable owner;
    IValidityVerifier public verifier;
    uint64 public lastEpoch;
    // Native HBAR amounts, including msg.value and call value, are tinybars on Hedera.
    uint256 public unallocatedEscrow;
    mapping(uint64 => bytes32) public epochClaimRoots;
    mapping(uint64 => bytes32) public epochMatrixRoots;
    mapping(uint64 => uint256) public epochRemaining;
    mapping(uint64 => mapping(address => bool)) public claimed;
    bool public halted;
    bytes32 public haltProofHash;
    uint64 public haltedAtEpoch;

    constructor(address initialVerifier) {
        owner = msg.sender;
        _setVerifier(initialVerifier);
    }

    modifier onlyOwner() {
        if (msg.sender != owner) revert NotOwner();
        _;
    }

    function deposit() external payable {
        if (halted) revert ContractHalted();
        if (msg.value == 0) revert ZeroAmount();
        unallocatedEscrow += msg.value;
        emit Deposited(msg.sender, msg.value);
    }

    function setVerifier(address newVerifier) external onlyOwner {
        _setVerifier(newVerifier);
    }

    function closeEpoch(
        uint64 epoch,
        bytes32 claimRoot,
        bytes32 matrixRoot,
        uint256 totalPayout,
        bytes calldata verifierProof
    ) external {
        if (halted) revert Halted();
        if (uint256(epoch) != uint256(lastEpoch) + 1) revert InvalidEpoch();
        if (claimRoot == bytes32(0)) revert InvalidClaimRoot();
        if (totalPayout == 0) revert ZeroAmount();
        if (totalPayout > unallocatedEscrow) revert InsufficientEscrow();
        if (!verifier.verifyClose(msg.sender, epoch, claimRoot, matrixRoot, totalPayout, verifierProof)) {
            revert InvalidClose();
        }

        lastEpoch = epoch;
        unallocatedEscrow -= totalPayout;
        epochClaimRoots[epoch] = claimRoot;
        epochMatrixRoots[epoch] = matrixRoot;
        epochRemaining[epoch] = totalPayout;
        emit EpochClosed(epoch, claimRoot, matrixRoot, totalPayout);
    }

    function haltWithChallenge(uint64 epoch, bytes32 proofHash, bytes calldata verifierProof) external {
        if (halted) revert Halted();
        if (epoch == 0 || epoch > lastEpoch || proofHash == bytes32(0)) revert InvalidChallenge();
        if (msg.sender != owner) {
            try IChallengeVerifier(address(verifier)).verifyChallenge(epoch, proofHash, verifierProof) returns (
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
        emit EscrowHalted(epoch, proofHash);
    }

    function claim(uint64 epoch, address payable publisher, uint256 amount, bytes32[] calldata proof) external {
        _claim(epoch, publisher, amount, proof);
    }

    function claimBatch(
        uint64 epoch,
        address payable[] calldata publishers,
        uint256[] calldata amounts,
        bytes32[][] calldata proofs
    ) external {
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
        (bool paid,) = publisher.call{value: amount}("");
        if (!paid) revert PayoutFailed();
        emit PayoutClaimed(epoch, publisher, amount);
    }
}
