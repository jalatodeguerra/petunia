//! Stable, non-zero `u64` IDs.
//!
//! Every ID serializes as a fixed 16-character lowercase hex string, which
//! sorts the same way as the `u64`. IDs are minted at command *build* time by
//! an [`IdGen`] (random in production, seeded in tests); `Document::apply`
//! never mints.

use core::fmt;
use core::num::NonZeroU64;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Parse a 16-char lowercase hex string into a non-zero `u64`.
pub fn parse_hex_id(s: &str) -> Result<NonZeroU64, String> {
    if s.len() != 16
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!(
            "invalid id {s:?}: expected 16 lowercase hex digits"
        ));
    }
    let v = u64::from_str_radix(s, 16).map_err(|e| format!("invalid id {s:?}: {e}"))?;
    NonZeroU64::new(v).ok_or_else(|| format!("invalid id {s:?}: zero is not a valid id"))
}

/// Implemented by every typed ID.
pub trait Id: Copy + Ord + fmt::Debug {
    fn from_raw(raw: NonZeroU64) -> Self;
    fn raw(self) -> NonZeroU64;
    /// First 8 hex digits, used in file names (`hero-1a2b3c4d.ron`).
    fn short_hex(self) -> String {
        format!("{:016x}", self.raw().get())[..8].to_string()
    }
}

macro_rules! define_id {
    ($($name:ident),* $(,)?) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub NonZeroU64);

        impl $name {
            /// Construct from a raw value. Panics on zero; intended for tests and fixtures.
            pub fn from_u64(v: u64) -> Self {
                Self(NonZeroU64::new(v).expect(concat!(stringify!($name), " must be non-zero")))
            }
        }

        impl Id for $name {
            fn from_raw(raw: NonZeroU64) -> Self { Self(raw) }
            fn raw(self) -> NonZeroU64 { self.0 }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:016x})"), self.0.get())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{:016x}", self.0.get())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&format!("{:016x}", self.0.get()))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
                parse_hex_id(&s).map(Self).map_err(serde::de::Error::custom)
            }
        }
    )*};
}

define_id!(
    SkeletonId,
    BoneId,
    SlotId,
    AttachmentId,
    SkinId,
    ClipId,
    ConstraintId,
    AssetId,
    ImageId,
    CelId,
    EventId,
    LayerGroupId,
    BoneMaskId,
);

/// Session ID generator. Not saved anywhere: documents carry no counter.
///
/// Uses SplitMix64, which is a bijection on `u64`, so a seeded generator
/// never repeats within 2^64 draws. Zero is skipped.
#[derive(Clone, Debug)]
pub struct IdGen {
    state: u64,
}

impl IdGen {
    /// Production constructor: seeded from OS entropy.
    #[cfg(feature = "authoring")]
    pub fn from_entropy() -> Self {
        let seed = getrandom::u64().expect("OS entropy unavailable");
        Self { state: seed }
    }

    /// Deterministic constructor for tests and replay fixtures.
    pub fn seeded(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Mint a fresh non-zero raw ID.
    pub fn next_raw(&mut self) -> NonZeroU64 {
        loop {
            if let Some(v) = NonZeroU64::new(self.next_u64()) {
                return v;
            }
        }
    }

    /// Mint a fresh typed ID: `let b: BoneId = ids.mint();`
    pub fn mint<T: Id>(&mut self) -> T {
        T::from_raw(self.next_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let id = BoneId::from_u64(0x7f3a9c1204b8e101);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"7f3a9c1204b8e101\"");
        assert_eq!(serde_json::from_str::<BoneId>(&json).unwrap(), id);
        assert_eq!(
            serde_json::to_string(&BoneId::from_u64(1)).unwrap(),
            "\"0000000000000001\""
        );
    }

    #[test]
    fn rejects_bad_hex() {
        for bad in [
            "\"0000000000000000\"",
            "\"7F3A9C1204B8E101\"",
            "\"123\"",
            "\"zzzzzzzzzzzzzzzz\"",
        ] {
            assert!(serde_json::from_str::<BoneId>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn seeded_gen_reproduces() {
        let mut a = IdGen::seeded(42);
        let mut b = IdGen::seeded(42);
        let xs: Vec<BoneId> = (0..100).map(|_| a.mint()).collect();
        let ys: Vec<BoneId> = (0..100).map(|_| b.mint()).collect();
        assert_eq!(xs, ys);
        let set: std::collections::BTreeSet<_> = xs.iter().collect();
        assert_eq!(set.len(), 100);
    }

    #[test]
    fn hex_order_matches_u64_order() {
        let a = BoneId::from_u64(0x00ff);
        let b = BoneId::from_u64(0x0f00);
        assert!(a < b);
        assert!(a.to_string() < b.to_string());
    }
}
