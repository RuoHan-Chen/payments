// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {BajillionEscrow} from "../src/BajillionEscrow.sol";
import {CommitteeVerifier} from "../src/CommitteeVerifier.sol";
import {OperatorVerifier} from "../src/OperatorVerifier.sol";

interface Vm {
    function addr(uint256 key) external returns (address);
    function sign(uint256 key, bytes32 digest) external returns (uint8, bytes32, bytes32);
    function chainId(uint256 newChainId) external;
    function deal(address account, uint256 balance) external;
    function expectRevert(bytes4 selector) external;
    function expectRevert(bytes calldata revertData) external;
    function prank(address sender) external;
    function prank(address sender, address origin) external;
    function setNonce(address account, uint64 nonce) external;
    function warp(uint256 timestamp) external;
}

contract BajillionEscrowTest {
    Vm private constant vm = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));
    address private constant OWNER = address(0xB001);
    address private constant OPERATOR = address(0xB002);
    address payable private constant ALICE = payable(address(0xA11CE));
    address payable private constant BOB = payable(address(0xB0B));
    bytes32 private constant MATRIX = bytes32(uint256(42));
    uint256 private constant TOTAL = 100_000_000;
    uint256 private constant AMOUNT = 1_234;
    uint256 private constant SECOND = 5_678;

    event log_named_uint(string key, uint256 val);
    event log_named_address(string key, address val);
    event log_named_bytes32(string key, bytes32 val);

    BajillionEscrow private escrow;

    function setUp() public {
        vm.chainId(296);
        OperatorVerifier verifier = new OperatorVerifier(OPERATOR);
        vm.setNonce(OWNER, 1);
        vm.prank(OWNER);
        escrow = new BajillionEscrow(address(verifier), 60);
        vm.deal(address(this), TOTAL);
    }

    function testDeposit() public {
        escrow.deposit{value: TOTAL}();
        require(escrow.unallocatedEscrow() == TOTAL && address(escrow).balance == TOTAL);
        vm.expectRevert(BajillionEscrow.ZeroAmount.selector);
        escrow.deposit();
    }

    function testDepositRevertsAfterHalt() public {
        escrow.deposit{value: TOTAL - 1}();
        _close(_leaf(ALICE, AMOUNT), AMOUNT);
        vm.prank(OWNER);
        escrow.haltWithChallenge(1, keccak256("omission"), "");
        vm.expectRevert(BajillionEscrow.ContractHalted.selector);
        escrow.deposit{value: 1}();
        require(escrow.unallocatedEscrow() == TOTAL - 1 - AMOUNT);
    }

    function testOwnerHaltAllowsBatchClaims() public {
        escrow.deposit{value: TOTAL}();
        _close(_leaf(ALICE, AMOUNT), AMOUNT);
        bytes32 proofHash = keccak256("omission");
        vm.prank(OWNER);
        escrow.haltWithChallenge(1, proofHash, "");
        require(escrow.halted() && escrow.haltProofHash() == proofHash);
        vm.expectRevert(BajillionEscrow.Halted.selector);
        escrow.closeEpoch(2, _leaf(BOB, SECOND), MATRIX, SECOND, _debit(SECOND), "");
        address payable[] memory publishers = new address payable[](1);
        publishers[0] = ALICE;
        uint256[] memory amounts = new uint256[](1);
        amounts[0] = AMOUNT;
        bytes32[][] memory proofs = new bytes32[][](1);
        proofs[0] = new bytes32[](0);
        uint256 before = ALICE.balance;
        escrow.claimBatch(1, publishers, amounts, proofs);
        require(ALICE.balance == before + AMOUNT);
    }

    function testCloseEpochStoresRootsAndReservesFunds() public {
        escrow.deposit{value: TOTAL}();
        bytes32 root = _leaf(ALICE, AMOUNT);
        _close(root, AMOUNT);
        require(escrow.lastEpoch() == 1);
        require(escrow.epochClaimRoots(1) == root && escrow.epochMatrixRoots(1) == MATRIX);
        require(escrow.unallocatedEscrow() == TOTAL - AMOUNT && escrow.epochRemaining(1) == AMOUNT);
    }

    function testSingleLeafClaimAndDuplicateRevert() public {
        escrow.deposit{value: TOTAL}();
        _close(_leaf(ALICE, AMOUNT), AMOUNT);
        uint256 before = ALICE.balance;
        bytes32[] memory proof = new bytes32[](0);
        escrow.claim(1, ALICE, AMOUNT, proof);
        require(ALICE.balance == before + AMOUNT);
        require(escrow.epochRemaining(1) == 0 && escrow.claimed(1, ALICE));
        vm.expectRevert(BajillionEscrow.AlreadyClaimed.selector);
        escrow.claim(1, ALICE, AMOUNT, proof);
    }

    function testMultiLeafClaimAndMerkleVector() public {
        escrow.deposit{value: TOTAL}();
        bytes32 leaf = _leaf(ALICE, AMOUNT);
        bytes32 sibling = _leaf(BOB, SECOND);
        bytes32 root = _root(leaf, sibling);
        bytes32[] memory proof = _proof(sibling);
        emit log_named_uint("chainId", block.chainid);
        emit log_named_address("escrowAddr", address(escrow));
        emit log_named_uint("epoch", 1);
        emit log_named_address("publisher", ALICE);
        emit log_named_uint("amount", AMOUNT);
        emit log_named_bytes32("leaf", leaf);
        emit log_named_bytes32("root", root);
        emit log_named_bytes32("proof[0]", proof[0]);
        _close(root, AMOUNT + SECOND);

        vm.expectRevert(BajillionEscrow.InvalidProof.selector);
        escrow.claim(1, ALICE, AMOUNT + 1, proof);
        uint256 before = ALICE.balance;
        escrow.claim(1, ALICE, AMOUNT, proof);
        require(ALICE.balance == before + AMOUNT && escrow.epochRemaining(1) == SECOND);
    }

    function testClaimBatchIsAtomic() public {
        escrow.deposit{value: TOTAL}();
        bytes32 leaf = _leaf(ALICE, AMOUNT);
        bytes32 sibling = _leaf(BOB, SECOND);
        _close(_root(leaf, sibling), AMOUNT + SECOND);

        address payable[] memory publishers = new address payable[](2);
        publishers[0] = ALICE;
        publishers[1] = BOB;
        uint256[] memory amounts = new uint256[](2);
        amounts[0] = AMOUNT;
        amounts[1] = SECOND;
        bytes32[][] memory proofs = new bytes32[][](2);
        proofs[0] = _proof(sibling);
        proofs[1] = _proof(sibling);

        uint256 aliceBefore = ALICE.balance;
        uint256 bobBefore = BOB.balance;
        vm.expectRevert(BajillionEscrow.InvalidProof.selector);
        escrow.claimBatch(1, publishers, amounts, proofs);
        require(ALICE.balance == aliceBefore && !escrow.claimed(1, ALICE));
        require(escrow.epochRemaining(1) == AMOUNT + SECOND);

        proofs[1] = _proof(leaf);
        escrow.claimBatch(1, publishers, amounts, proofs);
        require(ALICE.balance == aliceBefore + AMOUNT && BOB.balance == bobBefore + SECOND);
        require(escrow.epochRemaining(1) == 0 && escrow.claimed(1, ALICE) && escrow.claimed(1, BOB));
    }

    function testClaimCannotExceedEpochReservation() public {
        escrow.deposit{value: TOTAL}();
        _close(_leaf(ALICE, AMOUNT), AMOUNT - 1);
        vm.expectRevert(BajillionEscrow.ExceedsEpochRemaining.selector);
        escrow.claim(1, ALICE, AMOUNT, new bytes32[](0));
    }

    function testUnderfundedCloseReverts() public {
        escrow.deposit{value: TOTAL}();
        _close(_leaf(ALICE, AMOUNT), TOTAL);
        vm.expectRevert(BajillionEscrow.InsufficientEscrow.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(2, _leaf(ALICE, AMOUNT), MATRIX, 1, _debit(1), "");
    }

    function testNonMonotonicEpochReverts() public {
        escrow.deposit{value: TOTAL}();
        bytes32 root = _leaf(ALICE, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidEpoch.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(2, root, MATRIX, AMOUNT, _debit(AMOUNT), "");
        _close(root, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidEpoch.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, _debit(AMOUNT), "");
    }

    function testUnauthorizedCallerRevertsEvenWithOperatorOrigin() public {
        escrow.deposit{value: TOTAL}();
        bytes32 root = _leaf(ALICE, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidClose.selector);
        vm.prank(ALICE, OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, _debit(AMOUNT), "");
    }

    function testVerifierSwap() public {
        escrow.deposit{value: TOTAL}();
        OperatorVerifier next = new OperatorVerifier(ALICE);
        bytes32 root = _leaf(ALICE, AMOUNT);
        vm.expectRevert(BajillionEscrow.NotOwner.selector);
        vm.prank(OPERATOR);
        escrow.setVerifier(address(next));
        vm.prank(OWNER);
        escrow.setVerifier(address(next));
        require(address(escrow.verifier()) == address(next));
        vm.expectRevert(BajillionEscrow.InvalidClose.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, _debit(AMOUNT), "");
        vm.prank(ALICE);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, _debit(AMOUNT), "");
        require(escrow.lastEpoch() == 1);
    }

    function _close(bytes32 root, uint256 amount) private {
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, amount, _debit(amount), "");
    }

    function _debit(uint256 amount) private view returns (BajillionEscrow.CloseDeltas memory deltas) {
        deltas.payers = new address[](1);
        deltas.payers[0] = address(this);
        deltas.debits = new uint256[](1);
        deltas.debits[0] = amount;
        deltas.withdrawPayers = new address[](0);
        deltas.withdrawAmounts = new uint256[](0);
    }

    function testSegregatedDepositsCannotSubsidizeAnotherPayer() public {
        escrow.deposit{value: 1}();
        escrow.depositFor{value: TOTAL - 1}(BOB);
        require(escrow.payerEscrow(address(this)) == 1 && escrow.payerEscrow(BOB) == TOTAL - 1);
        vm.expectRevert(BajillionEscrow.InsufficientEscrow.selector);
        _close(_leaf(ALICE, AMOUNT), AMOUNT);
        require(escrow.totalPayerEscrow() == TOTAL);
    }

    function testDuplicatePayerRevertsAtomically() public {
        escrow.deposit{value: TOTAL}();
        BajillionEscrow.CloseDeltas memory deltas = _debit(AMOUNT);
        deltas.payers = new address[](2);
        deltas.payers[0] = address(this);
        deltas.payers[1] = address(this);
        deltas.debits = new uint256[](2);
        deltas.debits[0] = 1;
        deltas.debits[1] = AMOUNT - 1;
        vm.expectRevert(BajillionEscrow.DuplicatePayer.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, _leaf(ALICE, AMOUNT), MATRIX, AMOUNT, deltas, "");
        require(escrow.payerEscrow(address(this)) == TOTAL);
    }

    function testSoftWithdrawalCanBeClaimedAfterHaltAndForcedExit() public {
        escrow.deposit{value: TOTAL / 2}();
        escrow.requestSoftWithdraw(SECOND);
        BajillionEscrow.CloseDeltas memory deltas = _debit(AMOUNT);
        deltas.withdrawPayers = deltas.payers;
        deltas.withdrawAmounts = new uint256[](1);
        deltas.withdrawAmounts[0] = SECOND;
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, _leaf(ALICE, AMOUNT), MATRIX, AMOUNT, deltas, "");
        require(escrow.claimableWithdrawals(address(this)) == SECOND);
        vm.prank(OWNER);
        escrow.haltWithChallenge(1, keccak256("omission"), "");
        escrow.executeForcedWithdraw();
        require(escrow.totalPayerEscrow() == 0 && escrow.payerEscrow(address(this)) == 0);
        escrow.claimWithdrawal();
        uint256 before = ALICE.balance;
        escrow.claim(1, ALICE, AMOUNT, new bytes32[](0));
        require(ALICE.balance == before + AMOUNT && address(escrow).balance == 0);
    }

    function testPartiallySettledSoftWithdrawalDoesNotReserveTopUp() public {
        uint256 balance = TOTAL / 2;
        escrow.deposit{value: balance}();
        escrow.requestSoftWithdraw(balance);
        BajillionEscrow.CloseDeltas memory deltas = _debit(AMOUNT);
        deltas.withdrawPayers = deltas.payers;
        deltas.withdrawAmounts = new uint256[](1);
        deltas.withdrawAmounts[0] = balance - AMOUNT;
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, _leaf(ALICE, AMOUNT), MATRIX, AMOUNT, deltas, "");
        require(escrow.claimableWithdrawals(address(this)) == balance - AMOUNT);
        (uint256 pending,,) = escrow.softWithdrawals(address(this));
        require(pending == 0);
        escrow.deposit{value: AMOUNT}();
        escrow.requestSoftWithdraw(AMOUNT);
        (pending,,) = escrow.softWithdrawals(address(this));
        require(pending == AMOUNT);
    }

    function testForcedWithdrawalAfterDeadline() public {
        escrow.deposit{value: TOTAL / 2}();
        escrow.requestSoftWithdraw(1);
        escrow.requestForcedWithdraw();
        vm.warp(block.timestamp + 59);
        vm.expectRevert(BajillionEscrow.InvalidWithdrawal.selector);
        escrow.executeForcedWithdraw();
        vm.warp(block.timestamp + 1);
        _close(_leaf(ALICE, AMOUNT), AMOUNT);
        require(escrow.payerEscrow(address(this)) == TOTAL / 2 - AMOUNT);
        uint256 before = address(this).balance;
        escrow.executeForcedWithdraw();
        require(address(this).balance == before + TOTAL / 2 - AMOUNT);
        (uint256 soft,,) = escrow.softWithdrawals(address(this));
        require(soft == 0 && escrow.forcedWithdrawRequestedAt(address(this)) == 0);
        require(escrow.totalPayerEscrow() == 0 && escrow.epochRemaining(1) == AMOUNT);
        uint256 publisherBefore = ALICE.balance;
        escrow.claim(1, ALICE, AMOUNT, new bytes32[](0));
        require(ALICE.balance == publisherBefore + AMOUNT && address(escrow).balance == 0);
    }

    function testForcedExitBeforeCloseStillAllowsEpochAndLaterEpochsToClose() public {
        escrow.deposit{value: 10_000}();
        escrow.depositFor{value: 20_000}(BOB);
        escrow.requestSoftWithdraw(100);
        escrow.requestForcedWithdraw();
        vm.warp(block.timestamp + 60);
        escrow.executeForcedWithdraw();
        require(escrow.forcedExitCompleted(address(this)));
        escrow.depositFor{value: 1}(address(this));

        BajillionEscrow.CloseDeltas memory deltas;
        deltas.payers = new address[](2);
        deltas.payers[0] = address(this);
        deltas.payers[1] = BOB;
        deltas.debits = new uint256[](2);
        deltas.debits[0] = AMOUNT;
        deltas.debits[1] = SECOND;
        deltas.withdrawPayers = new address[](1);
        deltas.withdrawPayers[0] = address(this);
        deltas.withdrawAmounts = new uint256[](1);
        deltas.withdrawAmounts[0] = 100;
        uint256 payout = AMOUNT + SECOND;
        bytes32 root = _leaf(ALICE, payout);
        vm.deal(OPERATOR, AMOUNT);
        vm.expectRevert(abi.encodeWithSelector(BajillionEscrow.InvalidShortfallValue.selector, AMOUNT - 1, 0));
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, payout, deltas, "");
        vm.prank(OPERATOR);
        escrow.closeEpoch{value: AMOUNT - 1}(1, root, MATRIX, payout, deltas, "");
        require(!escrow.forcedExitCompleted(address(this)) && escrow.payerEscrow(BOB) == 20_000 - SECOND);
        require(escrow.claimableWithdrawals(address(this)) == 0);
        uint256 before = ALICE.balance;
        escrow.claim(1, ALICE, payout, new bytes32[](0));
        require(ALICE.balance == before + payout && address(escrow).balance == 20_000 - SECOND);

        vm.expectRevert(BajillionEscrow.InsufficientEscrow.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch{value: 1}(2, root, MATRIX, 1, _debit(1), "");
        BajillionEscrow.CloseDeltas memory next = _debit(SECOND);
        next.payers[0] = BOB;
        vm.prank(OPERATOR);
        escrow.closeEpoch(2, root, MATRIX, SECOND, next, "");
        require(escrow.lastEpoch() == 2 && escrow.epochRemaining(2) == SECOND);
    }

    function testForcedExitLockPreventsPayerRecoveringSpentFunds() public {
        address[] memory validators = new address[](3);
        for (uint256 i; i < validators.length; ++i) validators[i] = vm.addr(i + 1);
        CommitteeVerifier committee = new CommitteeVerifier(validators, 2);
        vm.prank(OWNER);
        escrow.setVerifier(address(committee));
        escrow.deposit{value: 100}();
        escrow.requestForcedWithdraw();
        bytes32 lockPayload = keccak256(
            abi.encode("FORCED_EXIT_LOCK", block.chainid, address(escrow), uint64(1), address(this), uint256(30))
        );
        bytes memory lockProof = _quorum(lockPayload);
        vm.expectRevert(BajillionEscrow.InvalidProof.selector);
        escrow.lockForcedExitDebit(1, address(this), 29, lockProof);
        escrow.lockForcedExitDebit(1, address(this), 30, lockProof);
        uint256 before = address(this).balance;
        vm.warp(block.timestamp + 60);
        escrow.executeForcedWithdraw();
        require(address(this).balance == before + 70);
        require(escrow.payerEscrow(address(this)) == 30);

        BajillionEscrow.CloseDeltas memory deltas = _debit(30);
        bytes32 root = _leaf(ALICE, 30);
        escrow.closeEpoch(1, root, MATRIX, 30, deltas, _closeProof(1, root, 30, deltas));
        require(escrow.forcedExitLockedDebit(address(this)) == 0 && escrow.forcedExitLockedEpoch(address(this)) == 0);
        uint256 publisherBefore = ALICE.balance;
        escrow.claim(1, ALICE, 30, new bytes32[](0));
        require(ALICE.balance == publisherBefore + 30);

        escrow.depositFor{value: 1}(BOB);
        BajillionEscrow.CloseDeltas memory next = _debit(1);
        next.payers[0] = BOB;
        escrow.closeEpoch(2, root, MATRIX, 1, next, _closeProof(2, root, 1, next));
        require(escrow.lastEpoch() == 2);
    }

    function _closeProof(uint64 epoch, bytes32 root, uint256 total, BajillionEscrow.CloseDeltas memory deltas)
        private returns (bytes memory)
    {
        return _quorum(keccak256(abi.encode(
            block.chainid, address(escrow), epoch, root, MATRIX, total,
            keccak256(abi.encode(deltas.payers, deltas.debits)),
            keccak256(abi.encode(deltas.withdrawPayers, deltas.withdrawAmounts))
        )));
    }

    function _quorum(bytes32 payload) private returns (bytes memory) {
        bytes32 digest = keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", payload));
        bytes[] memory sigs = new bytes[](2);
        for (uint256 i; i < sigs.length; ++i) {
            (uint8 v, bytes32 r, bytes32 s) = vm.sign(i + 1, digest);
            sigs[i] = abi.encodePacked(r, s, v);
        }
        return abi.encode(sigs);
    }

    receive() external payable {}

    function _leaf(address publisher, uint256 amount) private view returns (bytes32) {
        return
            keccak256(bytes.concat(keccak256(abi.encode(block.chainid, address(escrow), uint64(1), publisher, amount))));
    }

    function _root(bytes32 first, bytes32 second) private pure returns (bytes32) {
        (bytes32 low, bytes32 high) = uint256(first) < uint256(second) ? (first, second) : (second, first);
        return keccak256(bytes.concat(low, high));
    }

    function _proof(bytes32 sibling) private pure returns (bytes32[] memory proof) {
        proof = new bytes32[](1);
        proof[0] = sibling;
    }
}
