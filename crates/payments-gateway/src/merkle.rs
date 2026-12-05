use crate::{Address, Hash};
use sha3::{Digest, Keccak256};

pub fn keccak(bytes: &[u8]) -> Hash {
    Keccak256::digest(bytes).into()
}

pub fn leaf(chain_id: u64, escrow: Address, epoch: u64, publisher: Address, amount: u64) -> Hash {
    let mut words = [0; 160];
    words[24..32].copy_from_slice(&chain_id.to_be_bytes());
    words[44..64].copy_from_slice(&escrow);
    words[88..96].copy_from_slice(&epoch.to_be_bytes());
    words[108..128].copy_from_slice(&publisher);
    words[152..160].copy_from_slice(&amount.to_be_bytes());
    keccak(&keccak(&words))
}

fn pair(a: Hash, b: Hash) -> Hash {
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    let mut words = [0; 64];
    words[..32].copy_from_slice(&low);
    words[32..].copy_from_slice(&high);
    keccak(&words)
}

/// OpenZeppelin StandardMerkleTree layout; proofs are returned in input order.
pub fn tree(leaves: &[Hash]) -> Option<(Hash, Vec<Vec<Hash>>)> {
    if leaves.is_empty() {
        return None;
    }
    let mut ordered: Vec<_> = leaves.iter().copied().enumerate().collect();
    ordered.sort_by_key(|(_, leaf)| *leaf);
    let mut nodes = vec![[0; 32]; 2 * leaves.len() - 1];
    let mut positions = vec![0; leaves.len()];
    let len = nodes.len();
    for (i, (original, leaf)) in ordered.into_iter().enumerate() {
        let index = len - 1 - i;
        nodes[index] = leaf;
        positions[original] = index;
    }
    for index in (0..leaves.len() - 1).rev() {
        nodes[index] = pair(nodes[2 * index + 1], nodes[2 * index + 2]);
    }
    let proofs = positions
        .into_iter()
        .map(|mut index| {
            let mut proof = Vec::new();
            while index > 0 {
                proof.push(nodes[if index % 2 == 0 { index - 1 } else { index + 1 }]);
                index = (index - 1) / 2;
            }
            proof
        })
        .collect();
    Some((nodes[0], proofs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_hex;

    #[test]
    fn matches_foundry_vector() {
        let escrow = parse_hex("51278e88447849a44ec4be802944E35CFf1E9Ce5").unwrap();
        let alice = parse_hex("00000000000000000000000000000000000A11cE").unwrap();
        let bob = parse_hex("0000000000000000000000000000000000000b0b").unwrap();
        let a = leaf(296, escrow, 1, alice, 1234);
        let b = leaf(296, escrow, 1, bob, 5678);
        assert_eq!(
            hex::encode(a),
            "e02d1f8295a2e99079278e6f3e0bb60e8d84b5ee7046a1b47f478cda7160ef67"
        );
        assert_eq!(
            hex::encode(b),
            "b56868373dbb6cdc184a87b01b3f8dab9aed81473c6cf9d9b7cce03f949b803e"
        );
        let (root, proofs) = tree(&[a, b]).unwrap();
        assert_eq!(
            hex::encode(root),
            "d4a0a71bb994032968719a5979d61bacbf1041f4bab5f37eee5a9d7018da1531"
        );
        assert_eq!(proofs, vec![vec![b], vec![a]]);
    }
}
