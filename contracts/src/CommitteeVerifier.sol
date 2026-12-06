// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {IValidityVerifier} from "./IValidityVerifier.sol";

contract CommitteeVerifier is IValidityVerifier {
    error InvalidCommittee();

    uint256 private constant HALF_ORDER = 0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF5D576E7357A4501DDFE92F46681B20A0;
    bytes32 private constant OMISSION_CHALLENGE = keccak256("BAJILLION_OMISSION_CHALLENGE_V1");
    uint256 public immutable threshold;
    uint256 public immutable validatorCount;
    mapping(address => bool) public isValidator;

    constructor(address[] memory validators_, uint256 threshold_) {
        if (threshold_ == 0 || threshold_ > validators_.length) revert InvalidCommittee();
        threshold = threshold_;
        validatorCount = validators_.length;
        for (uint256 i; i < validators_.length; ++i) {
            address validator = validators_[i];
            if (validator == address(0) || isValidator[validator]) revert InvalidCommittee();
            isValidator[validator] = true;
        }
    }

    function verifyClose(
        address,
        uint64 epoch,
        bytes32 claimRoot,
        bytes32 matrixRoot,
        uint256 totalPayout,
        bytes32 debitsHash,
        bytes32 withdrawalsHash,
        bytes calldata verifierProof
    ) external view override returns (bool) {
        return _verify(
            keccak256(
                abi.encode(
                    block.chainid, msg.sender, epoch, claimRoot, matrixRoot, totalPayout, debitsHash, withdrawalsHash
                )
            ),
            verifierProof
        );
    }

    function verifyForcedExitLock(uint64 epoch, address payer, uint256 lockedDebit, bytes calldata proof)
        external view override returns (bool)
    {
        return _verify(
            keccak256(abi.encode("FORCED_EXIT_LOCK", block.chainid, msg.sender, epoch, payer, lockedDebit)), proof
        );
    }

    function verifyChallenge(uint64 epoch, bytes32 proofHash, bytes calldata verifierProof)
        external
        view
        returns (bool)
    {
        return _verify(
            keccak256(abi.encode(OMISSION_CHALLENGE, block.chainid, msg.sender, epoch, proofHash)), verifierProof
        );
    }

    function _verify(bytes32 payloadHash, bytes calldata verifierProof) private view returns (bool) {
        if (verifierProof.length == 0) return false;
        bytes[] memory sigs = abi.decode(verifierProof, (bytes[]));
        if (sigs.length < threshold || sigs.length > validatorCount) return false;
        bytes32 digest = keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", payloadHash));
        address[] memory signers = new address[](sigs.length);
        for (uint256 i; i < sigs.length; ++i) {
            bytes memory sig = sigs[i];
            if (sig.length != 65) return false;
            bytes32 r;
            bytes32 s;
            uint8 v;
            assembly ("memory-safe") {
                r := mload(add(sig, 0x20))
                s := mload(add(sig, 0x40))
                v := byte(0, mload(add(sig, 0x60)))
            }
            if (uint256(s) > HALF_ORDER || (v != 27 && v != 28)) return false;
            address signer = ecrecover(digest, v, r, s);
            if (!isValidator[signer]) return false;
            for (uint256 j; j < i; ++j) {
                if (signers[j] == signer) return false;
            }
            signers[i] = signer;
        }
        return true;
    }
}
