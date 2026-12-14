// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Data keys wrapped under a key-encryption key the caller never holds.
//!
//! A product keeps each data key (a per-record encryption key, a
//! pseudonymisation key) only in wrapped form, and asks a [`KeyWrap`] to
//! wrap a new one, unwrap one when it needs it, and rewrap one under the
//! current key version after a rotation. [`LocalKeyWrap`] is the adapter
//! over keys the product reads itself, such as `_file` secrets: AES-256 key
//! wrap with padding (RFC 5649, NIST SP 800-38F KWP-AE and KWP-AD) through
//! `aws-lc-rs`. An adapter over a key management service implements the
//! same trait, so a product has one code path. Neither a data key nor a
//! key-encryption key reaches an error, a log line or a `Debug` rendering.
//! The interface and the versioning are our own design: no specification
//! governs them (#622).

use std::collections::BTreeMap;
use std::fmt;

use aws_lc_rs::key_wrap::{AES_256, AesKek, KeyWrapPadded};
use secrecy::{ExposeSecret, SecretSlice};
use thiserror::Error;
use zeroize::Zeroizing;

/// The bytes of an AES-256 key-encryption key.
const KEK_LEN: usize = 32;

/// The bytes RFC 5649 §4.1 adds to a wrapped key at most: the 8-byte
/// integrity check register and up to 7 bytes of padding.
const OVERHEAD: usize = 15;

/// A data key in clear, zeroed on drop and never rendered.
pub struct DataKey(SecretSlice<u8>);

impl DataKey {
    /// Holds `bytes` as a data key.
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(SecretSlice::from(bytes))
    }

    /// The key's bytes, for the one call that uses them.
    #[must_use]
    pub fn expose(&self) -> &[u8] {
        self.0.expose_secret()
    }
}

impl fmt::Debug for DataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DataKey({})", crate::REDACTED)
    }
}

/// A data key wrapped under one version of a named key-encryption key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrapped {
    /// The key-encryption key's name.
    pub key_id: String,
    /// The version of that key that wrapped it.
    pub version: u32,
    /// The wrapped bytes.
    pub bytes: Vec<u8>,
}

/// A wrap, unwrap or rewrap that failed. No variant carries key material.
#[derive(Debug, Error)]
pub enum KeyWrapError {
    /// A key-encryption key is not 32 bytes.
    #[error("version {version} of the key-encryption key {key_id} is {len} bytes, not 32")]
    KeyLength {
        /// The key's name.
        key_id: String,
        /// The version.
        version: u32,
        /// Its length.
        len: usize,
    },
    /// A key-encryption key given in hex is not 64 hex digits.
    #[error("version {version} of the key-encryption key {key_id} is not 64 hex digits")]
    Hex {
        /// The key's name.
        key_id: String,
        /// The version.
        version: u32,
    },
    /// A version is given twice.
    #[error("version {version} of the key-encryption key {key_id} is given twice")]
    Repeated {
        /// The key's name.
        key_id: String,
        /// The version.
        version: u32,
    },
    /// The adapter holds no version of its key.
    #[error("the key-encryption key {0} has no version")]
    NoVersion(String),
    /// A wrapped key names another key-encryption key.
    #[error("the wrapped key names the key-encryption key {wrapped}, not {held}")]
    OtherKey {
        /// The key it names.
        wrapped: String,
        /// The key this adapter holds.
        held: String,
    },
    /// A wrapped key names a version the adapter does not hold.
    #[error("the key-encryption key {key_id} has no version {version}")]
    UnknownVersion {
        /// The key's name.
        key_id: String,
        /// The version.
        version: u32,
    },
    /// An empty data key, which RFC 5649 cannot wrap.
    #[error("an empty data key cannot be wrapped")]
    Empty,
    /// The wrap failed.
    #[error("the data key could not be wrapped")]
    Wrap,
    /// The wrapped bytes do not unwrap under their key: a wrong key or
    /// version, or bytes that were changed (RFC 5649 §3).
    #[error("the wrapped key fails its integrity check under {key_id} version {version}")]
    Unwrap {
        /// The key's name.
        key_id: String,
        /// The version.
        version: u32,
    },
}

/// Wraps data keys under a named key-encryption key, so the caller holds
/// only wrapped bytes and never that key.
pub trait KeyWrap {
    /// Wraps `key` under the current version.
    ///
    /// # Errors
    ///
    /// The adapter's [`KeyWrapError`] when the key cannot be wrapped.
    fn wrap(&self, key: &DataKey) -> Result<Wrapped, KeyWrapError>;

    /// Unwraps `wrapped` under the version it names.
    ///
    /// # Errors
    ///
    /// The adapter's [`KeyWrapError`] for another key, an unknown version,
    /// or bytes that fail their integrity check.
    fn unwrap(&self, wrapped: &Wrapped) -> Result<DataKey, KeyWrapError>;

    /// Wraps the key inside `wrapped` again under the current version, the
    /// data key never leaving the adapter.
    ///
    /// # Errors
    ///
    /// Every error of [`KeyWrap::unwrap`] and [`KeyWrap::wrap`].
    fn rewrap(&self, wrapped: &Wrapped) -> Result<Wrapped, KeyWrapError>;
}

/// The local adapter: the versions of one AES-256 key-encryption key held
/// in memory, the newest wrapping and every one unwrapping, with AES key
/// wrap with padding (RFC 5649).
pub struct LocalKeyWrap {
    key_id: String,
    versions: BTreeMap<u32, SecretSlice<u8>>,
}

impl fmt::Debug for LocalKeyWrap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalKeyWrap")
            .field("key_id", &self.key_id)
            .field("versions", &self.versions.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl LocalKeyWrap {
    /// An adapter for the key-encryption key `key_id`, with no version yet.
    #[must_use]
    pub fn new(key_id: impl Into<String>) -> Self {
        Self {
            key_id: key_id.into(),
            versions: BTreeMap::new(),
        }
    }

    /// Adds version `version` of the key, 32 bytes.
    ///
    /// # Errors
    ///
    /// [`KeyWrapError::KeyLength`] for another length, and
    /// [`KeyWrapError::Repeated`] for a version given twice.
    pub fn with_version(mut self, version: u32, key: &[u8]) -> Result<Self, KeyWrapError> {
        if key.len() != KEK_LEN {
            return Err(KeyWrapError::KeyLength {
                key_id: self.key_id,
                version,
                len: key.len(),
            });
        }
        if self.versions.contains_key(&version) {
            return Err(KeyWrapError::Repeated {
                key_id: self.key_id,
                version,
            });
        }
        self.versions
            .insert(version, SecretSlice::from(key.to_vec()));
        Ok(self)
    }

    /// Adds version `version` of the key as 64 hex digits, the form a
    /// `_file` secret holds it in; surrounding white space is ignored.
    ///
    /// # Errors
    ///
    /// [`KeyWrapError::Hex`] for text that is not 64 hex digits, and every
    /// error of [`LocalKeyWrap::with_version`].
    pub fn with_hex_version(self, version: u32, hex: &str) -> Result<Self, KeyWrapError> {
        let Some(key) = decode_hex(hex.trim()) else {
            return Err(KeyWrapError::Hex {
                key_id: self.key_id,
                version,
            });
        };
        self.with_version(version, &key)
    }

    /// The newest version and its key.
    fn current(&self) -> Result<(u32, &SecretSlice<u8>), KeyWrapError> {
        self.versions
            .last_key_value()
            .map(|(version, key)| (*version, key))
            .ok_or_else(|| KeyWrapError::NoVersion(self.key_id.clone()))
    }

    /// The key of `version`.
    fn kek(&self, version: u32, key: &SecretSlice<u8>) -> Result<AesKek, KeyWrapError> {
        AesKek::new(&AES_256, key.expose_secret()).map_err(|_unspecified| KeyWrapError::KeyLength {
            key_id: self.key_id.clone(),
            version,
            len: key.expose_secret().len(),
        })
    }
}

impl KeyWrap for LocalKeyWrap {
    fn wrap(&self, key: &DataKey) -> Result<Wrapped, KeyWrapError> {
        if key.expose().is_empty() {
            return Err(KeyWrapError::Empty);
        }
        let (version, kek) = self.current()?;
        let mut output = vec![0; key.expose().len().saturating_add(OVERHEAD)];
        let bytes = self
            .kek(version, kek)?
            .wrap_with_padding(key.expose(), &mut output)
            .map_err(|_unspecified| KeyWrapError::Wrap)?
            .to_vec();
        Ok(Wrapped {
            key_id: self.key_id.clone(),
            version,
            bytes,
        })
    }

    fn unwrap(&self, wrapped: &Wrapped) -> Result<DataKey, KeyWrapError> {
        if wrapped.key_id != self.key_id {
            return Err(KeyWrapError::OtherKey {
                wrapped: wrapped.key_id.clone(),
                held: self.key_id.clone(),
            });
        }
        let kek =
            self.versions
                .get(&wrapped.version)
                .ok_or_else(|| KeyWrapError::UnknownVersion {
                    key_id: self.key_id.clone(),
                    version: wrapped.version,
                })?;
        let mut output = Zeroizing::new(vec![0; wrapped.bytes.len()]);
        let plain = self
            .kek(wrapped.version, kek)?
            .unwrap_with_padding(&wrapped.bytes, &mut output)
            .map_err(|_unspecified| KeyWrapError::Unwrap {
                key_id: self.key_id.clone(),
                version: wrapped.version,
            })?;
        Ok(DataKey::new(plain.to_vec()))
    }

    fn rewrap(&self, wrapped: &Wrapped) -> Result<Wrapped, KeyWrapError> {
        self.wrap(&self.unwrap(wrapped)?)
    }
}

/// The bytes of `hex`, 64 hex digits, or `None` for any other text.
fn decode_hex(hex: &str) -> Option<Zeroizing<Vec<u8>>> {
    let digits = hex.as_bytes();
    if digits.len() != KEK_LEN.saturating_mul(2) {
        return None;
    }
    let value = |digit: u8| {
        char::from(digit)
            .to_digit(16)
            .and_then(|v| u8::try_from(v).ok())
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(KEK_LEN));
    let (pairs, rest) = digits.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    for [high, low] in pairs {
        bytes.push(value(*high)?.checked_mul(16)?.checked_add(value(*low)?)?);
    }
    Some(bytes)
}
