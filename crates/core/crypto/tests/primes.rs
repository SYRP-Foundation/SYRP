// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3 and B4: prime testing and generation over `BigInteger`.

use syrp_crypto::Primes;
use syrp_maths::BigInteger;

/// Enough rounds that a composite passes with a probability below 2^-60.
const CERTAINTY: u32 = 30;

fn is_prime(n: impl Into<BigInteger>) -> bool {
    Primes::is_probably_prime(&n.into(), CERTAINTY)
}

#[test]
fn b4_small_numbers_match_a_sieve() {
    const N: usize = 20_000;
    let mut composite = vec![false; N];
    composite[..2].fill(true);
    for i in 2..N {
        if !composite[i] {
            for multiple in (i * i..N).step_by(i) {
                composite[multiple] = true;
            }
        }
    }
    for (n, composite) in composite.into_iter().enumerate() {
        assert_eq!(is_prime(n as u64), !composite, "{n}");
    }
}

#[test]
fn b4_numbers_below_two_are_not_prime() {
    for n in [1, 0, -1, -2, -7, i64::MIN] {
        assert!(!is_prime(n), "{n}");
    }
}

#[test]
fn b4_carmichael_numbers_and_strong_pseudoprimes_are_composite() {
    // Carmichael numbers, the last two with no factor below 211 and 271.
    for n in [
        561_u64,
        1105,
        1729,
        2465,
        2821,
        6601,
        8911,
        41_041,
        825_265,
        56_052_361,
        118_901_521,
    ] {
        assert!(!is_prime(n), "{n}");
    }
    // The smallest strong pseudoprimes to every prime base up to 7, and up to 23.
    for n in [3_215_031_751_u64, 3_825_123_056_546_413_051] {
        assert!(!is_prime(n), "{n}");
    }
}

#[test]
fn b4_published_primes_are_prime() {
    // Mersenne primes, and their neighbours with a composite exponent.
    for exponent in [31, 61, 89, 107, 127, 521] {
        assert!(
            is_prime(mersenne(exponent)),
            "2^{exponent} - 1 should be prime"
        );
    }
    for exponent in [67, 101, 103, 257] {
        assert!(
            !is_prime(mersenne(exponent)),
            "2^{exponent} - 1 is composite"
        );
    }
    // The field prime of Curve25519, and the 768-bit prime of RFC 2409 §6.1.
    assert!(is_prime(
        &(&BigInteger::from(1) << 255) - &BigInteger::from(19)
    ));
    let oakley = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74\
                  020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F1437\
                  4FE1356D6D51C245E485B576625E7EC6F44C42E9A63A3620FFFFFFFFFFFFFFFF";
    assert!(is_prime(BigInteger::parse(oakley, 16).unwrap()));
}

fn mersenne(exponent: u32) -> BigInteger {
    &(&BigInteger::from(1) << exponent) - &BigInteger::from(1)
}

#[test]
fn b4_created_primes_have_the_requested_length() {
    for bits in 0..=80 {
        let prime = Primes::create_probable_prime(bits, CERTAINTY, &[bits.cast_signed(), 5, 9]);
        assert_eq!(prime.highest_bit(), Some(bits.max(2) - 1), "{bits} bits");
        assert!(is_prime(prime), "{bits} bits");
    }
}

#[test]
fn b4_seeded_primes_are_pinned() {
    let prime = |seeds: &[i32]| {
        Primes::create_probable_prime(128, CERTAINTY, seeds)
            .to_string_radix(16, 32)
            .unwrap()
    };
    assert_eq!(prime(&[1, 2, 3]), "ab46e8fcb06c0a0d664bbbf2a51e7853");
    assert_ne!(prime(&[1, 2, 3]), prime(&[3, 2, 1]));
    assert_ne!(prime(&[1, 1]), prime(&[1]));
    assert_ne!(prime(&[1, 1]), prime(&[2, 2]));
    assert_ne!(prime(&[-1]), prime(&[1]));
}

#[test]
fn b4_unseeded_primes_differ() {
    let make = || Primes::create_probable_prime(96, CERTAINTY, &[]);
    assert_ne!(make(), make());
}
