// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The local key wrap: the NIST SP 800-38F KWP-AE and KWP-AD vectors for
//! AES-256 (CAVP `kwtestvectors.zip`, `KWP_AE_256.txt` and
//! `KWP_AD_256.txt`), versions and rotation, and no key material shown.

use ferrohealth_secret::key_wrap::{DataKey, KeyWrap, KeyWrapError, LocalKeyWrap, Wrapped};

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2).unwrap(), 16).unwrap())
        .collect()
}

/// `(K, P, C)` of KWP-AE with AES-256: COUNT = 0 of the plaintext lengths
/// 8, 64, 72 and 248 bits.
const ENCRYPT: [(&str, &str, &str); 4] = [
    (
        "95da2700ca6fd9a52554ee2a8df1386f5b94a1a60ed8a4aef60a8d61ab5f225a",
        "d1",
        "06ba7ae6f3248cfdcf267507fa001bc4",
    ),
    (
        "3517f0efa7f0c4d74f91af83ece5e7503bcc5ab82907a6e4b7ed34d87b69ab1d",
        "897e0456b289ad31",
        "0b06a9b635d50cda9d4210cb3a71f990",
    ),
    (
        "70da43aac823c6dd37d1109f5b18feb4503c973288989745e2cc1cc21d9570c6",
        "edf17d966ed896aee3",
        "d67b5b2ad15c645450e23b5e7b6d682f8ae20e716d470db7",
    ),
    (
        "e9bb7f44c7baafbf392ab912589a2f8db53268106eafb74689bb1833136e6113",
        "ffe952604834bff899e63658f34246815c91597eb40a21729e0a8a959b61f2",
        "15b9f06fbc765e5e3d55d6b824616f21921d2a6918ee7bf1406b524274e170b4a78333ca5ee92af5",
    ),
];

fn wrapper(kek: &str) -> LocalKeyWrap {
    LocalKeyWrap::new("kek").with_hex_version(1, kek).unwrap()
}

fn wrapped(version: u32, bytes: Vec<u8>) -> Wrapped {
    Wrapped {
        key_id: "kek".to_owned(),
        version,
        bytes,
    }
}

#[test]
fn the_kwp_ae_vectors_wrap_and_unwrap() {
    for (kek, plain, cipher) in ENCRYPT {
        let local = wrapper(kek);
        let wrapped = local.wrap(&DataKey::new(hex(plain))).unwrap();
        assert_eq!(hex(cipher), wrapped.bytes, "K = {kek}");
        assert_eq!(1, wrapped.version);
        assert_eq!(hex(plain), local.unwrap(&wrapped).unwrap().expose());
    }
}

#[test]
fn the_kwp_ad_vectors_unwrap_or_fail_their_integrity_check() {
    let local = wrapper("09ab4286a845c18bb481da91c39a58fd52ed78d54973fc41f25163a0c33f4727");
    let key = local
        .unwrap(&wrapped(
            1,
            hex("0a180a84b01fc1e44b9f9301cc89af95de758219015abc86c3e48e764e7379246ae7209aaa4f889d"),
        ))
        .unwrap();
    assert_eq!(
        hex("4c1b6accb492c88b10a56a56eb9b6d6ed9797056a559fe3f0c7c0429a200af"),
        key.expose()
    );
    // NOTE: KWP_AD_256.txt, [PLAINTEXT LENGTH = 8], COUNT = 4: FAIL.
    let failing = wrapper("c32cb3e1e41a4b9f4de79989957866f5dd48dba38c22a6ebb80e14c84bdd9534");
    assert!(matches!(
        failing.unwrap(&wrapped(1, hex("c29b05c2619a58ecc1d239e7a34273cd"))),
        Err(KeyWrapError::Unwrap { version: 1, .. })
    ));
}

const OLD: &str = "95da2700ca6fd9a52554ee2a8df1386f5b94a1a60ed8a4aef60a8d61ab5f225a";
const NEW: &str = "3517f0efa7f0c4d74f91af83ece5e7503bcc5ab82907a6e4b7ed34d87b69ab1d";

#[test]
fn the_newest_version_wraps_and_a_rewrap_moves_a_key_to_it() {
    let before = wrapper(OLD);
    let data = [7u8; 32];
    let old = before.wrap(&DataKey::new(data.to_vec())).unwrap();
    let rotated = LocalKeyWrap::new("kek")
        .with_hex_version(1, OLD)
        .unwrap()
        .with_hex_version(2, &format!("  {NEW}\n"))
        .unwrap();
    assert_eq!(
        &data,
        rotated.unwrap(&old).unwrap().expose(),
        "an old version still unwraps"
    );
    let moved = rotated.rewrap(&old).unwrap();
    assert_eq!(2, moved.version);
    assert_ne!(old.bytes, moved.bytes);
    assert_eq!(&data, rotated.unwrap(&moved).unwrap().expose());
    assert_eq!(
        2,
        rotated.wrap(&DataKey::new(data.to_vec())).unwrap().version
    );
    assert!(matches!(
        before.unwrap(&moved),
        Err(KeyWrapError::UnknownVersion { version: 2, .. })
    ));
}

#[test]
fn keys_and_wrapped_keys_that_cannot_be_used_are_refused() {
    let short = LocalKeyWrap::new("kek").with_version(1, &[0; 16]);
    assert!(matches!(
        short,
        Err(KeyWrapError::KeyLength { len: 16, .. })
    ));
    for bad in ["", "zz", OLD.get(..62).unwrap(), &format!("{OLD}00")] {
        assert!(
            matches!(
                LocalKeyWrap::new("kek").with_hex_version(1, bad),
                Err(KeyWrapError::Hex { .. })
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        wrapper(OLD).with_hex_version(1, NEW),
        Err(KeyWrapError::Repeated { version: 1, .. })
    ));
    assert!(matches!(
        LocalKeyWrap::new("kek").wrap(&DataKey::new(vec![1])),
        Err(KeyWrapError::NoVersion(_))
    ));
    assert!(matches!(
        wrapper(OLD).wrap(&DataKey::new(Vec::new())),
        Err(KeyWrapError::Empty)
    ));
    let other = Wrapped {
        key_id: "another".to_owned(),
        version: 1,
        bytes: vec![0; 16],
    };
    assert!(matches!(
        wrapper(OLD).unwrap(&other),
        Err(KeyWrapError::OtherKey { .. })
    ));
}

#[test]
fn no_key_material_is_shown() {
    let data = DataKey::new(hex("d1d2d3d4d5d6d7d8"));
    assert_eq!("DataKey(***)", format!("{data:?}"));
    let local = wrapper(OLD);
    let shown = format!("{local:?}");
    assert!(!shown.contains(OLD) && !shown.contains("95da"), "{shown}");
    let hex_error = LocalKeyWrap::new("kek")
        .with_hex_version(1, &format!("{}zz", OLD.get(..62).unwrap()))
        .unwrap_err();
    let failing = wrapper(OLD).unwrap(&wrapped(1, vec![0; 24])).unwrap_err();
    for error in [
        hex_error.to_string(),
        failing.to_string(),
        format!("{failing:?}"),
    ] {
        assert!(!error.contains(OLD.get(..16).unwrap()), "{error}");
    }
}
