// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: published digest vectors, and streaming against one-shot hashing.

use std::collections::HashSet;
use std::io::{self, Read};

use proptest::prelude::*;
use syrp_crypto::{CryptoError, Md5, Sha256, Whirlpool};
use syrp_error::Diagnostic;
use syrp_io::{File, InputStream, IoError, IoErrorKind, MemoryInputStream};

const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz";
const ALNUM: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const DIGITS: &str =
    "12345678901234567890123456789012345678901234567890123456789012345678901234567890";

#[test]
fn b1_md5_matches_the_rfc_1321_suite() {
    for (text, expected) in [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("a", "0cc175b9c0f1b6a831c399e269772661"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (ALPHABET, "c3fcd3d76192e4007dfb496cca67e13b"),
        (ALNUM, "d174ab98d277d9f5a5611c2c9f419d9f"),
        (DIGITS, "57edf4a22be3c955ac49da2e2107b67a"),
    ] {
        assert_eq!(Md5::from_utf8(text).to_hex_string(), expected, "{text:?}");
    }
}

#[test]
fn b1_sha256_matches_the_fips_180_4_vectors() {
    let million = "a".repeat(1_000_000);
    for (text, expected) in [
        (
            "",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            &million,
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
    ] {
        assert_eq!(Sha256::from_utf8(text).to_hex_string(), expected);
    }
}

#[test]
fn b1_whirlpool_matches_the_iso_vectors() {
    let million = "a".repeat(1_000_000);
    for (text, expected) in [
        (
            "",
            "19fa61d75522a4669b44e39c1d2e1726c530232130d407f89afee0964997f7a7\
             3e83be698b288febcf88e3e03c4f0757ea8964e59b63d93708b138cc42a66eb3",
        ),
        (
            "a",
            "8aca2602792aec6f11a67206531fb7d7f0dff59413145e6973c45001d0087b42\
             d11bc645413aeff63a42391a39145a591a92200d560195e53b478584fdae231a",
        ),
        (
            "abc",
            "4e2448a4c6f486bb16b6562c73b4020bf3043e3a731bce721ae1b303d97e6d4c\
             7181eebdb6c57e277d0e34957114cbd6c797fc9d95d8b582d225292076d4eef5",
        ),
        (
            "message digest",
            "378c84a4126e2dc6e56dcc7458377aac838d00032230f53ce1f5700c0ffb4d3b\
             8421557659ef55c106b4b52ac5a4aaa692ed920052838f3362e86dbd37a8903e",
        ),
        (
            ALPHABET,
            "f1d754662636ffe92c82ebb9212a484a8d38631ead4238f5442ee13b8054e41b\
             08bf2a9251c30b6a0b8aae86177ab4a6f68f673e7207865d5d9819a3dba4eb3b",
        ),
        (
            ALNUM,
            "dc37e008cf9ee69bf11f00ed9aba26901dd7c28cdec066cc6af42e40f82f3a1e\
             08eba26629129d8fb7cb57211b9281a65517cc879d7b962142c65f5a7af01467",
        ),
        (
            DIGITS,
            "466ef18babb0154d25b9d38a6414f5c08784372bccb204d6549c4afadb601429\
             4d5bd8df2a6c44e538cd047b2681a51a2c60481e88c5a20b2c2a80cf3a9a083b",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijk",
            "2a987ea40f917061f5d6f0a0e4644f488a7a5a52deee656207c562f988e95c69\
             16bdc8031bc5be1b7b947639fe050b56939baaa0adff9ae6745b7b181c3be3fd",
        ),
        (
            &million,
            "0c99005beb57eff50a7cf005560ddf5d29057fd86b20bfd62deca0f1ccea4af5\
             1fc15490eddc47af32bb2b66c34ff9ad8c6008ad677f77126953b226e4ed8b01",
        ),
    ] {
        assert_eq!(Whirlpool::from_utf8(text).to_hex_string(), expected);
    }
}

/// Gives out its data in the listed chunk sizes (cycled), with an `Interrupted` error before
/// every read, and fails for good at `fail_at`.
struct Chunked<'a> {
    inner: MemoryInputStream<'a>,
    sizes: Vec<usize>,
    reads: usize,
    fail_at: Option<u64>,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        if self.reads % 2 == 1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.fail_at.is_some_and(|at| self.inner.position() >= at) {
            return Err(io::Error::other("disk gone"));
        }
        let size = self.sizes[self.reads / 2 % self.sizes.len()].min(buf.len());
        self.inner.read(&mut buf[..size])
    }
}

impl InputStream for Chunked<'_> {
    fn total_length(&mut self) -> Option<u64> {
        None
    }
    fn position(&self) -> u64 {
        self.inner.position()
    }
    fn set_position(&mut self, position: u64) -> Result<(), IoError> {
        self.inner.set_position(position)
    }
}

fn chunked<'a>(data: &'a [u8], sizes: &[usize]) -> Chunked<'a> {
    Chunked {
        inner: MemoryInputStream::new(data),
        sizes: sizes.to_vec(),
        reads: 0,
        fail_at: None,
    }
}

proptest! {
    #[test]
    fn b1_streaming_equals_one_shot(
        data in proptest::collection::vec(any::<u8>(), 0..20_000),
        sizes in proptest::collection::vec(1usize..10_000, 1..8),
        start in 0usize..200,
        max in proptest::option::of(0u64..25_000),
    ) {
        let start = start.min(data.len());
        let rest = &data[start..];
        let len = max.map_or(rest.len(), |m| rest.len().min(m as usize));
        let expected = &rest[..len];
        let mut stream = chunked(&data, &sizes);

        stream.set_position(start as u64).unwrap();
        prop_assert_eq!(Md5::from_input_stream(&mut stream, max).unwrap(), Md5::from_bytes(expected));
        prop_assert_eq!(stream.position(), (start + len) as u64);

        stream.set_position(start as u64).unwrap();
        prop_assert_eq!(
            Sha256::from_input_stream(&mut stream, max).unwrap(),
            Sha256::from_bytes(expected)
        );

        stream.set_position(start as u64).unwrap();
        prop_assert_eq!(
            Whirlpool::from_input_stream(&mut stream, max).unwrap(),
            Whirlpool::from_bytes(expected)
        );
    }
}

#[test]
fn b1_a_failed_read_is_a_coded_error() {
    let mut stream = chunked(&[7; 100], &[30]);
    stream.fail_at = Some(60);
    let err = Sha256::from_input_stream(&mut stream, None).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-CRYPTO-0001");
    let CryptoError::Read(source) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(source.kind(), IoErrorKind::Io);
    assert!(std::error::Error::source(&err).is_some());

    // The limit is reached before the failure, so the bad part is never read.
    stream.set_position(0).unwrap();
    assert_eq!(
        Sha256::from_input_stream(&mut stream, Some(60)).unwrap(),
        Sha256::from_bytes(&[7; 60])
    );
}

#[test]
fn b1_files_hash_like_their_contents() {
    let data: Vec<u8> = (0..20_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let path = std::env::temp_dir().join(format!("syrp-crypto-hash-{}.bin", std::process::id()));
    std::fs::write(&path, &data).unwrap();
    let file = File::new(&path).unwrap();
    let hashes = (
        Md5::from_file(&file),
        Sha256::from_file(&file),
        Whirlpool::from_file(&file),
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(hashes.0.unwrap(), Md5::from_bytes(&data));
    assert_eq!(hashes.1.unwrap(), Sha256::from_bytes(&data));
    assert_eq!(hashes.2.unwrap(), Whirlpool::from_bytes(&data));

    let err = Sha256::from_file(&file).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-CRYPTO-0001");
}

#[test]
fn b1_values_compare_hash_and_format() {
    let (a, b) = (Md5::from_utf8("a"), Md5::from_utf8("b"));
    assert_ne!(a, b);
    assert_eq!(HashSet::from([a, b, Md5::from_bytes(b"a")]).len(), 2);
    assert_eq!(a.to_string(), a.to_hex_string());
    assert_eq!(a.raw_data()[..2], [0x0c, 0xc1]);
    assert_eq!(format!("{a:?}"), format!("Md5({a})"));
    assert_eq!(Whirlpool::default().raw_data(), [0; 64]);
    assert_ne!(Sha256::default(), Sha256::from_bytes(&[]));
}
