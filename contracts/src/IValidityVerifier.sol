// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

interface IValidityVerifier {
    function verifyClose(
        address caller,
        uint64 epoch,
        bytes32 claimRoot,
        bytes32 matrixRoot,
        uint256 totalPayout,
        bytes32 debitsHash,
        bytes32 withdrawalsHash,
        bytes calldata verifierProof
    ) external view returns (bool);

    function verifyChallenge(address caller, uint64 epoch, bytes32 proofHash, bytes calldata verifierProof)
        external view returns (bool);
}
