// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {BajillionEscrow} from "../src/BajillionEscrow.sol";
import {CommitteeVerifier} from "../src/CommitteeVerifier.sol";
import {OperatorVerifier} from "../src/OperatorVerifier.sol";

interface CommitteeVm {
    function addr(uint256) external returns (address);
    function chainId(uint256) external;
    function deal(address, uint256) external;
    function expectRevert(bytes4) external;
    function prank(address) external;
    function sign(uint256, bytes32) external returns (uint8, bytes32, bytes32);
}

contract CommitteeVerifierTest {
    CommitteeVm private constant vm = CommitteeVm(address(uint160(uint256(keccak256("hevm cheat code")))));
    address private constant FIXTURE_ESCROW = address(0x1234);
    bytes32 private constant CLAIM = bytes32(uint256(2));
    bytes32 private constant MATRIX = bytes32(uint256(3));
    uint256 private constant TOTAL = 400;
    uint256 private constant CURVE_ORDER = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;
    CommitteeVerifier private committee;
    event log_named_bytes32(string name, bytes32 value);
    event log_named_bytes(string name, bytes value);

    function setUp() public {
        vm.chainId(296);
        address[] memory validators = new address[](3);
        for (uint256 i; i < validators.length; ++i) {
            validators[i] = vm.addr(i + 1);
        }
        committee = new CommitteeVerifier(validators, 2);
    }

    function testThresholdAndVector() public {
        bytes32 digest = _closeDigest(FIXTURE_ESCROW, 1, CLAIM, TOTAL);
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _sign(1, digest);
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        sigs = new bytes[](2);
        sigs[0] = _sign(1, digest);
        sigs[1] = _sign(2, digest);
        emit log_named_bytes32("committee_digest", digest);
        emit log_named_bytes("committee_proof", abi.encode(sigs));
        require(_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        sigs = new bytes[](3);
        for (uint256 i; i < 3; ++i) {
            sigs[i] = _sign(i + 1, digest);
        }
        require(_verify(FIXTURE_ESCROW, abi.encode(sigs)));
    }

    function testRejectsDuplicateNonValidatorHighSAndWrongDomain() public {
        bytes32 digest = _closeDigest(FIXTURE_ESCROW, 1, CLAIM, TOTAL);
        bytes[] memory sigs = new bytes[](2);
        sigs[0] = _sign(1, digest);
        sigs[1] = sigs[0];
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        sigs[1] = _sign(4, digest);
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(2, digest);
        sigs[1] = abi.encodePacked(r, bytes32(CURVE_ORDER - uint256(s)), v == 27 ? uint8(28) : uint8(27));
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        sigs[1] = abi.encodePacked(r, s, uint8(1));
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
        sigs[1] = _sign(2, digest);
        require(!_verify(address(0x4321), abi.encode(sigs)));
        vm.chainId(297);
        require(!_verify(FIXTURE_ESCROW, abi.encode(sigs)));
    }

    function testSwapAndCommitteeHaltPreservesClaims() public {
        OperatorVerifier operator = new OperatorVerifier(address(this));
        BajillionEscrow escrow = new BajillionEscrow(address(operator));
        escrow.setVerifier(address(committee));
        vm.deal(address(this), TOTAL);
        escrow.deposit{value: TOTAL}();
        address payable publisher = payable(address(0x999));
        bytes32 claim = keccak256(
            bytes.concat(keccak256(abi.encode(block.chainid, address(escrow), uint64(1), publisher, uint256(3))))
        );
        bytes[] memory sigs = _quorum(_closeDigest(address(escrow), 1, claim, 3));
        escrow.closeEpoch(1, claim, MATRIX, 3, abi.encode(sigs));
        bytes32 proof = keccak256("omission");
        vm.expectRevert(BajillionEscrow.InvalidChallenge.selector);
        vm.prank(address(55));
        escrow.haltWithChallenge(1, proof, abi.encode(sigs));
        bytes32 digest = _digest(
            keccak256(
                abi.encode(
                    keccak256("BAJILLION_OMISSION_CHALLENGE_V1"), block.chainid, address(escrow), uint64(1), proof
                )
            )
        );
        vm.prank(address(55));
        escrow.haltWithChallenge(1, proof, abi.encode(_quorum(digest)));
        require(escrow.halted() && escrow.haltedAtEpoch() == 1 && escrow.haltProofHash() == proof);
        vm.expectRevert(BajillionEscrow.Halted.selector);
        escrow.closeEpoch(2, claim, MATRIX, 3, "");
        escrow.claim(1, publisher, 3, new bytes32[](0));
        require(publisher.balance == 3);
    }

    function _quorum(bytes32 digest) private returns (bytes[] memory sigs) {
        sigs = new bytes[](2);
        sigs[0] = _sign(1, digest);
        sigs[1] = _sign(2, digest);
    }

    function _verify(address escrow, bytes memory proof) private returns (bool) {
        vm.prank(escrow);
        return committee.verifyClose(address(this), 1, CLAIM, MATRIX, TOTAL, proof);
    }

    function _closeDigest(address escrow, uint64 epoch, bytes32 claim, uint256 total) private view returns (bytes32) {
        return _digest(keccak256(abi.encode(block.chainid, escrow, epoch, claim, MATRIX, total)));
    }

    function _digest(bytes32 hash) private pure returns (bytes32) {
        return keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", hash));
    }

    function _sign(uint256 key, bytes32 digest) private returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(key, digest);
        return abi.encodePacked(r, s, v);
    }
}
