// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {BajillionTokenEscrow} from "../src/BajillionTokenEscrow.sol";
import {CommitteeVerifier} from "../src/CommitteeVerifier.sol";

interface TokenVm {
    function addr(uint256) external returns (address);
    function expectRevert(bytes4) external;
    function prank(address) external;
    function sign(uint256, bytes32) external returns (uint8, bytes32, bytes32);
    function warp(uint256) external;
}

contract MockUSDC {
    uint8 public constant decimals = 6;
    mapping(address => uint256) public balanceOf;
    mapping(address => mapping(address => uint256)) public allowance;
    uint8 private behavior;

    function setBehavior(uint8 value) external {
        behavior = value;
    }

    function mint(address account, uint256 amount) external {
        balanceOf[account] += amount;
    }

    function mintAndApprove(address account, address spender, uint256 amount) external {
        balanceOf[account] += amount;
        allowance[account][spender] = amount;
    }

    function approve(address spender, uint256 amount) external returns (bool) {
        allowance[msg.sender][spender] = amount;
        return true;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        return move(msg.sender, to, amount);
    }

    function transferFrom(address from, address to, uint256 amount) external returns (bool) {
        allowance[from][msg.sender] -= amount;
        return move(from, to, amount);
    }

    function move(address from, address to, uint256 amount) private returns (bool) {
        if (behavior == 1) return false;
        balanceOf[from] -= amount;
        balanceOf[to] += behavior == 3 ? amount - 1 : amount;
        if (behavior == 2) assembly { return(0, 0) }
        return true;
    }
}

contract BajillionTokenEscrowTest {
    TokenVm private constant vm = TokenVm(address(uint160(uint256(keccak256("hevm cheat code")))));
    address private constant PAYER = address(0x1001);
    address payable private constant PUB1 = payable(address(0x2001));
    address payable private constant PUB2 = payable(address(0x2002));
    address payable private constant PUB3 = payable(address(0x2003));
    bytes32 private constant MATRIX = bytes32(uint256(1));
    MockUSDC private usdc;
    BajillionTokenEscrow private escrow;

    function setUp() public {
        address[] memory validators = new address[](3);
        for (uint256 i; i < 3; ++i) validators[i] = vm.addr(i + 1);
        usdc = new MockUSDC();
        escrow = new BajillionTokenEscrow(address(new CommitteeVerifier(validators, 2)), 60, address(usdc));
        usdc.mint(address(this), 1_000_000);
        usdc.approve(address(escrow), type(uint256).max);
    }

    function testCommitteeCloseAndClaimsAfterPermissionlessHalt() public {
        escrow.deposit(300_000);
        escrow.depositFor(PAYER, 400_000);
        vm.prank(PAYER);
        escrow.requestSoftWithdraw(100_000);
        bytes32 leaf1 = leaf(PUB1);
        bytes32 leaf2 = leaf(PUB2);
        bytes32 leaf3 = leaf(PUB3);
        bytes32 branch = pair(leaf1, leaf2);
        bytes32 root = pair(branch, leaf3);
        BajillionTokenEscrow.CloseDeltas memory deltas;
        deltas.payers = new address[](2);
        deltas.payers[0] = address(this);
        deltas.payers[1] = PAYER;
        deltas.debits = new uint256[](2);
        deltas.debits[0] = 100_000;
        deltas.debits[1] = 200_000;
        deltas.withdrawPayers = new address[](1);
        deltas.withdrawPayers[0] = PAYER;
        deltas.withdrawAmounts = new uint256[](1);
        deltas.withdrawAmounts[0] = 100_000;
        bytes32 digest = keccak256(abi.encode(
            block.chainid, address(escrow), uint64(1), root, MATRIX, uint256(300_000),
            keccak256(abi.encode(deltas.payers, deltas.debits)),
            keccak256(abi.encode(deltas.withdrawPayers, deltas.withdrawAmounts))
        ));
        vm.expectRevert(BajillionTokenEscrow.InvalidClose.selector);
        escrow.closeEpoch(1, root, MATRIX, 300_000, deltas, signatures(digest, 1));
        escrow.closeEpoch(1, root, MATRIX, 300_000, deltas, signatures(digest, 2));
        require(escrow.payerEscrow(PAYER) == 100_000 && escrow.claimableWithdrawals(PAYER) == 100_000);

        bytes32 proofHash = keccak256("omission");
        bytes32 challenge = keccak256(abi.encode(
            block.chainid, address(escrow), keccak256("BAJILLION_CHALLENGE_V1"), uint64(1), proofHash
        ));
        vm.prank(PUB1);
        escrow.haltWithChallenge(1, proofHash, signatures(challenge, 2));
        require(escrow.halted() && escrow.haltProofHash() == proofHash);
        vm.expectRevert(BajillionTokenEscrow.ContractHalted.selector);
        escrow.depositFor(PAYER, 1);
        vm.expectRevert(BajillionTokenEscrow.Halted.selector);
        escrow.closeEpoch(2, root, MATRIX, 300_000, deltas, "");

        vm.prank(PAYER);
        escrow.executeForcedWithdraw();
        vm.prank(PAYER);
        escrow.claimWithdrawal();
        require(usdc.balanceOf(PAYER) == 200_000);
        bytes32[] memory proof = new bytes32[](2);
        proof[0] = leaf2;
        proof[1] = leaf3;
        escrow.claim(1, PUB1, 100_000, proof);
        address payable[] memory pubs = new address payable[](2);
        pubs[0] = PUB2;
        pubs[1] = PUB3;
        uint256[] memory amounts = new uint256[](2);
        amounts[0] = 100_000;
        amounts[1] = 100_000;
        bytes32[][] memory proofs = new bytes32[][](2);
        proofs[0] = proof;
        proofs[0][0] = leaf1;
        proofs[1] = new bytes32[](1);
        proofs[1][0] = branch;
        escrow.claimBatch(1, pubs, amounts, proofs);
        require(usdc.balanceOf(PUB1) == 100_000 && usdc.balanceOf(PUB2) == 100_000 && usdc.balanceOf(PUB3) == 100_000);
        require(escrow.epochRemaining(1) == 0 && usdc.balanceOf(address(escrow)) == 200_000);
    }

    function testForcedDelayAndTransferReturnValues() public {
        usdc.setBehavior(1);
        vm.expectRevert(BajillionTokenEscrow.PayoutFailed.selector);
        escrow.deposit(10);
        usdc.setBehavior(3);
        vm.expectRevert(BajillionTokenEscrow.InexactTransfer.selector);
        escrow.deposit(10);
        require(escrow.totalPayerEscrow() == 0);
        usdc.setBehavior(2);
        escrow.deposit(10);
        escrow.requestForcedWithdraw();
        vm.expectRevert(BajillionTokenEscrow.InvalidWithdrawal.selector);
        escrow.executeForcedWithdraw();
        vm.warp(block.timestamp + 60);
        usdc.setBehavior(1);
        vm.expectRevert(BajillionTokenEscrow.PayoutFailed.selector);
        escrow.executeForcedWithdraw();
        require(escrow.totalPayerEscrow() == 10);
        usdc.setBehavior(2);
        escrow.executeForcedWithdraw();
        require(usdc.balanceOf(address(this)) == 1_000_000 && escrow.totalPayerEscrow() == 0);
    }

    function testCloseAfterForcedDelayDebitsSpendBeforeExit() public {
        escrow.deposit(300_000);
        escrow.requestForcedWithdraw();
        vm.warp(block.timestamp + 60);

        bytes32 root = leaf(PUB1);
        BajillionTokenEscrow.CloseDeltas memory deltas;
        deltas.payers = new address[](1);
        deltas.payers[0] = address(this);
        deltas.debits = new uint256[](1);
        deltas.debits[0] = 100_000;
        deltas.withdrawPayers = new address[](0);
        deltas.withdrawAmounts = new uint256[](0);
        bytes32 digest = keccak256(abi.encode(
            block.chainid, address(escrow), uint64(1), root, MATRIX, uint256(100_000),
            keccak256(abi.encode(deltas.payers, deltas.debits)),
            keccak256(abi.encode(deltas.withdrawPayers, deltas.withdrawAmounts))
        ));
        escrow.closeEpoch(1, root, MATRIX, 100_000, deltas, signatures(digest, 2));
        require(escrow.payerEscrow(address(this)) == 200_000);

        uint256 before = usdc.balanceOf(address(this));
        escrow.executeForcedWithdraw();
        require(usdc.balanceOf(address(this)) == before + 200_000 && escrow.totalPayerEscrow() == 0);
        require(usdc.balanceOf(address(escrow)) == 100_000 && escrow.epochRemaining(1) == 100_000);
    }

    function testForcedExitBeforeCloseStillAllowsEpochAndLaterEpochsToClose() public {
        escrow.depositFor(PAYER, 300_000);
        escrow.deposit(300_000);
        vm.prank(PAYER);
        escrow.requestForcedWithdraw();
        vm.warp(block.timestamp + 60);
        vm.prank(PAYER);
        escrow.executeForcedWithdraw();
        require(usdc.balanceOf(PAYER) == 300_000 && escrow.forcedExitCompleted(PAYER));

        BajillionTokenEscrow.CloseDeltas memory deltas;
        deltas.payers = new address[](2);
        deltas.payers[0] = PAYER;
        deltas.payers[1] = address(this);
        deltas.debits = new uint256[](2);
        deltas.debits[0] = 40_000;
        deltas.debits[1] = 60_000;
        deltas.withdrawPayers = new address[](0);
        deltas.withdrawAmounts = new uint256[](0);
        bytes32 root = leaf(PUB1);
        bytes memory proof = closeProof(1, root, 100_000, deltas);
        usdc.approve(address(escrow), 40_000);
        usdc.setBehavior(3);
        vm.expectRevert(BajillionTokenEscrow.InexactTransfer.selector);
        escrow.closeEpoch(1, root, MATRIX, 100_000, deltas, proof);
        usdc.setBehavior(0);
        uint256 before = usdc.balanceOf(address(this));
        escrow.closeEpoch(1, root, MATRIX, 100_000, deltas, proof);
        require(usdc.balanceOf(address(this)) == before - 40_000 && !escrow.forcedExitCompleted(PAYER));
        require(usdc.allowance(address(this), address(escrow)) == 0);
        escrow.claim(1, PUB1, 100_000, new bytes32[](0));
        require(usdc.balanceOf(PUB1) == 100_000 && usdc.balanceOf(address(escrow)) == 240_000);

        deltas.payers = new address[](1);
        deltas.payers[0] = address(this);
        deltas.debits = new uint256[](1);
        deltas.debits[0] = 100_000;
        root = keccak256(bytes.concat(keccak256(abi.encode(block.chainid, address(escrow), uint64(2), PUB1, uint256(100_000)))));
        escrow.closeEpoch(2, root, MATRIX, 100_000, deltas, closeProof(2, root, 100_000, deltas));
        require(escrow.lastEpoch() == 2 && escrow.epochRemaining(2) == 100_000);
        require(escrow.totalPayerEscrow() == 140_000);
    }

    function testForcedExitLockPreventsPayerRecoveringSpentFunds() public {
        escrow.depositFor(PAYER, 300_000);
        escrow.deposit(200_000);
        vm.prank(PAYER);
        escrow.requestForcedWithdraw();
        bytes32 payload = keccak256(
            abi.encode("FORCED_EXIT_LOCK", block.chainid, address(escrow), uint64(1), PAYER, uint256(100_000))
        );
        escrow.lockForcedExitDebit(1, PAYER, 100_000, signatures(payload, 2));
        vm.warp(block.timestamp + 60);
        vm.prank(PAYER);
        escrow.executeForcedWithdraw();
        require(usdc.balanceOf(PAYER) == 200_000 && escrow.payerEscrow(PAYER) == 100_000);

        BajillionTokenEscrow.CloseDeltas memory deltas;
        deltas.payers = new address[](1);
        deltas.payers[0] = PAYER;
        deltas.debits = new uint256[](1);
        deltas.debits[0] = 100_000;
        deltas.withdrawPayers = new address[](0);
        deltas.withdrawAmounts = new uint256[](0);
        bytes32 root = leaf(PUB1);
        usdc.approve(address(escrow), 0);
        uint256 before = usdc.balanceOf(address(this));
        escrow.closeEpoch(1, root, MATRIX, 100_000, deltas, closeProof(1, root, 100_000, deltas));
        require(usdc.balanceOf(address(this)) == before);
        require(escrow.forcedExitLockedDebit(PAYER) == 0 && escrow.forcedExitLockedEpoch(PAYER) == 0);
        escrow.claim(1, PUB1, 100_000, new bytes32[](0));
        require(usdc.balanceOf(PUB1) == 100_000);

        deltas.payers[0] = address(this);
        root = keccak256(bytes.concat(keccak256(abi.encode(block.chainid, address(escrow), uint64(2), PUB1, uint256(100_000)))));
        escrow.closeEpoch(2, root, MATRIX, 100_000, deltas, closeProof(2, root, 100_000, deltas));
        require(escrow.lastEpoch() == 2);
    }

    function closeProof(uint64 epoch, bytes32 root, uint256 payout, BajillionTokenEscrow.CloseDeltas memory deltas)
        private
        returns (bytes memory)
    {
        bytes32 digest = keccak256(abi.encode(
            block.chainid, address(escrow), epoch, root, MATRIX, payout,
            keccak256(abi.encode(deltas.payers, deltas.debits)),
            keccak256(abi.encode(deltas.withdrawPayers, deltas.withdrawAmounts))
        ));
        return signatures(digest, 2);
    }

    function leaf(address publisher) private view returns (bytes32) {
        return keccak256(bytes.concat(keccak256(abi.encode(block.chainid, address(escrow), uint64(1), publisher, uint256(100_000)))));
    }

    function pair(bytes32 a, bytes32 b) private pure returns (bytes32) {
        return a < b ? keccak256(abi.encodePacked(a, b)) : keccak256(abi.encodePacked(b, a));
    }

    function signatures(bytes32 digest, uint256 count) private returns (bytes memory) {
        digest = keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", digest));
        bytes[] memory sigs = new bytes[](count);
        for (uint256 i; i < count; ++i) {
            (uint8 v, bytes32 r, bytes32 s) = vm.sign(i + 1, digest);
            sigs[i] = abi.encodePacked(r, s, v);
        }
        return abi.encode(sigs);
    }
}
