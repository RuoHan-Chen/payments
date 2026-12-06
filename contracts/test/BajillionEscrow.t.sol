// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {BajillionEscrow} from "../src/BajillionEscrow.sol";
import {OperatorVerifier} from "../src/OperatorVerifier.sol";

interface Vm {
    function chainId(uint256 newChainId) external;
    function deal(address account, uint256 balance) external;
    function expectRevert(bytes4 selector) external;
    function prank(address sender) external;
    function prank(address sender, address origin) external;
    function setNonce(address account, uint64 nonce) external;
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
        escrow = new BajillionEscrow(address(verifier));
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
        escrow.closeEpoch(2, _leaf(BOB, SECOND), MATRIX, SECOND, "");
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
        escrow.closeEpoch(2, _leaf(ALICE, AMOUNT), MATRIX, 1, "");
    }

    function testNonMonotonicEpochReverts() public {
        escrow.deposit{value: TOTAL}();
        bytes32 root = _leaf(ALICE, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidEpoch.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(2, root, MATRIX, AMOUNT, "");
        _close(root, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidEpoch.selector);
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, "");
    }

    function testUnauthorizedCallerRevertsEvenWithOperatorOrigin() public {
        escrow.deposit{value: TOTAL}();
        bytes32 root = _leaf(ALICE, AMOUNT);
        vm.expectRevert(BajillionEscrow.InvalidClose.selector);
        vm.prank(ALICE, OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, "");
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
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, "");
        vm.prank(ALICE);
        escrow.closeEpoch(1, root, MATRIX, AMOUNT, "");
        require(escrow.lastEpoch() == 1);
    }

    function _close(bytes32 root, uint256 amount) private {
        vm.prank(OPERATOR);
        escrow.closeEpoch(1, root, MATRIX, amount, "");
    }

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
