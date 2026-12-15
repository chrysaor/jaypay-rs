use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::{Uuid, Variant, Version};

const DIGITS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPublicId {
    WrongPrefix,
    WrongLength,
    NotLowercaseHex,
    WrongVersion,
}

impl fmt::Display for InvalidPublicId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::WrongPrefix => "a public id starts with the prefix of its resource",
            Self::WrongLength => "a public id has 32 digits after its prefix",
            Self::NotLowercaseHex => "the digits of a public id are lowercase hex",
            Self::WrongVersion => "a public id is a UUID of a version its resource takes",
        })
    }
}

impl std::error::Error for InvalidPublicId {}

fn of_version(uuid: Uuid, versions: &[Version]) -> Result<Uuid, InvalidPublicId> {
    let taken = uuid.get_variant() == Variant::RFC4122
        && uuid
            .get_version()
            .is_some_and(|version| versions.contains(&version));
    if taken {
        Ok(uuid)
    } else {
        Err(InvalidPublicId::WrongVersion)
    }
}

fn parsed(text: &str, prefix: &str, versions: &[Version]) -> Result<Uuid, InvalidPublicId> {
    let digits = text
        .strip_prefix(prefix)
        .ok_or(InvalidPublicId::WrongPrefix)?;
    if digits.len() != DIGITS {
        return Err(InvalidPublicId::WrongLength);
    }
    if !digits
        .bytes()
        .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(InvalidPublicId::NotLowercaseHex);
    }
    let uuid = Uuid::try_parse(digits).map_err(|_| InvalidPublicId::NotLowercaseHex)?;
    of_version(uuid, versions)
}

macro_rules! public_id {
    ($name:ident, $prefix:literal, $versions:expr) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(Uuid);

        impl $name {
            const PREFIX: &'static str = $prefix;
            const VERSIONS: &'static [Version] = &$versions;

            pub fn generate() -> Self {
                Self(Uuid::now_v7())
            }

            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl TryFrom<Uuid> for $name {
            type Error = InvalidPublicId;

            fn try_from(uuid: Uuid) -> Result<Self, Self::Error> {
                of_version(uuid, Self::VERSIONS).map(Self)
            }
        }

        impl FromStr for $name {
            type Err = InvalidPublicId;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                parsed(text, Self::PREFIX, Self::VERSIONS).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}{}", Self::PREFIX, self.0.simple())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(de::Error::custom)
            }
        }

        #[cfg(feature = "sqlx")]
        impl sqlx::Type<sqlx::Postgres> for $name {
            fn type_info() -> sqlx::postgres::PgTypeInfo {
                <Uuid as sqlx::Type<sqlx::Postgres>>::type_info()
            }
        }

        #[cfg(feature = "sqlx")]
        impl sqlx::Encode<'_, sqlx::Postgres> for $name {
            fn encode_by_ref(
                &self,
                buffer: &mut sqlx::postgres::PgArgumentBuffer,
            ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
                <Uuid as sqlx::Encode<'_, sqlx::Postgres>>::encode_by_ref(&self.0, buffer)
            }
        }

        #[cfg(feature = "sqlx")]
        impl sqlx::Decode<'_, sqlx::Postgres> for $name {
            fn decode(
                value: sqlx::postgres::PgValueRef<'_>,
            ) -> Result<Self, sqlx::error::BoxDynError> {
                let uuid = <Uuid as sqlx::Decode<'_, sqlx::Postgres>>::decode(value)?;
                Ok(Self::try_from(uuid)?)
            }
        }
    };
}

public_id!(PaymentPublicId, "pay_", [Version::SortRand]);
public_id!(RefundPublicId, "rfd_", [Version::SortRand]);
public_id!(PayoutPublicId, "po_", [Version::SortRand]);
public_id!(
    RemittancePublicId,
    "rem_",
    [Version::SortRand, Version::Random]
);
