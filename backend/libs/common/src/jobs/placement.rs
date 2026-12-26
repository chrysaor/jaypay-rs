use crate::config::{self, ConfigError};

pub const VARIABLE: &str = "SCHEDULED_JOBS";
const HERE: &str = "here";
const APART: &str = "apart";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Here,
    Apart,
}

impl Placement {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::parse(config::optional(VARIABLE)?.as_deref())
    }

    pub fn parse(value: Option<&str>) -> Result<Self, ConfigError> {
        match value.map(str::trim) {
            None | Some(HERE) => Ok(Self::Here),
            Some(APART) => Ok(Self::Apart),
            Some(_) => Err(ConfigError::because(format!(
                "{VARIABLE} must be {HERE} or {APART}"
            ))),
        }
    }

    pub fn runs_here(self) -> bool {
        self == Self::Here
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jobs_run_here_unless_the_variable_says_apart_and_no_other_word_is_taken() {
        assert_eq!(Placement::parse(None), Ok(Placement::Here));
        assert_eq!(Placement::parse(Some("here")), Ok(Placement::Here));
        assert_eq!(Placement::parse(Some(" apart ")), Ok(Placement::Apart));
        assert!(Placement::parse(Some("")).is_err());
        assert!(Placement::parse(Some("Apart")).is_err());
        assert!(Placement::parse(Some("true")).is_err());
        assert!(Placement::Here.runs_here());
        assert!(!Placement::Apart.runs_here());
    }
}
