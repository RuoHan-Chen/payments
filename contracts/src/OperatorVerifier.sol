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

    function verifyChallenge(address caller, uint64, bytes32, bytes calldata)
        external view override returns (bool)
    {
        return caller == operator;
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
