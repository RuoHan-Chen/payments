// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

import {IValidityVerifier} from "./IValidityVerifier.sol";

contract OperatorVerifier is IValidityVerifier {
    error InvalidOperator();

    address public immutable operator;

    constructor(address operator_) {
        if (operator_ == address(0)) revert InvalidOperator();
        operator = operator_;
    }

    function verifyForcedExitLock(uint64 epoch, address payer, uint256 lockedDebit, bytes calldata proof)
        external view override returns (bool)
    {
        if (proof.length != 65) return false;
        bytes32 r = bytes32(proof[0:32]);
        bytes32 s = bytes32(proof[32:64]);
        uint8 v = uint8(proof[64]);
        if (uint256(s) > HALF_ORDER || (v != 27 && v != 28)) return false;
        bytes32 payload = keccak256(abi.encode("FORCED_EXIT_LOCK", block.chainid, msg.sender, epoch, payer, lockedDebit));
        return ecrecover(keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", payload)), v, r, s) == operator;
    }

    function verifyChallenge(address, uint64, bytes32, bytes calldata) external pure override returns (bool) {
        return false;
    }

    function verifyClose(address caller, uint64, bytes32, bytes32, uint256, bytes32, bytes32, bytes calldata)
        external
        view
        override
        returns (bool)
    {
        return caller == operator;
    }
}
