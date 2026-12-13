use std::ffi::OsString;

/// An environment variable that was renamed, and is still read under its old name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenamedEnvVar {
    /// The current name, which takes precedence.
    pub name: &'static str,

    /// The old name, read when [`Self::name`] is unset or empty.
    pub legacy_name: &'static str,
}

impl RenamedEnvVar {
    /// The name and value of the first non-empty variable, preferring [`Self::name`].
    ///
    /// Warns once if only the legacy name is set, or if both are set to different values.
    pub fn get(&self) -> Option<(&'static str, String)> {
        self.get_with(|name| std::env::var_os(name))
    }

    /// The value of the first non-empty variable, preferring [`Self::name`].
    pub fn value(&self) -> Option<String> {
        self.get().map(|(_, value)| value)
    }

    fn get_with(&self, get: impl Fn(&str) -> Option<OsString>) -> Option<(&'static str, String)> {
        let Self { name, legacy_name } = *self;

        let non_empty = |name: &str| {
            let value = get(name).filter(|value| !value.is_empty())?;
            let value = value.into_string();
            if value.is_err() {
                re_log::warn_once!("{name} env var is not valid UTF-8");
            }
            value.ok()
        };

        let legacy_value = non_empty(legacy_name);
        let Some(value) = non_empty(name) else {
            let legacy_value = legacy_value?;
            re_log::warn_once!("{legacy_name} is deprecated; use {name} instead");
            return Some((legacy_name, legacy_value));
        };
        if legacy_value.is_some_and(|legacy_value| legacy_value != value) {
            re_log::warn_once!("Both {name} and {legacy_name} are set; using {name}");
        }
        Some((name, value))
    }
}

#[cfg(test)]
mod tests {
    use super::RenamedEnvVar;

    const VAR: RenamedEnvVar = RenamedEnvVar {
        name: "NEW",
        legacy_name: "OLD",
    };

    fn get(vars: &[(&str, &str)]) -> Option<(&'static str, String)> {
        VAR.get_with(|name| {
            vars.iter()
                .find(|(var, _)| *var == name)
                .map(|(_, value)| (*value).into())
        })
    }

    #[test]
    fn prefers_the_new_name() {
        assert_eq!(
            get(&[("NEW", "new"), ("OLD", "old")]),
            Some(("NEW", "new".to_owned()))
        );
    }

    #[test]
    fn falls_back_to_the_legacy_name() {
        assert_eq!(get(&[("OLD", "old")]), Some(("OLD", "old".to_owned())));
        assert_eq!(
            get(&[("NEW", ""), ("OLD", "old")]),
            Some(("OLD", "old".to_owned()))
        );
    }

    #[test]
    fn ignores_empty_values() {
        assert_eq!(get(&[]), None);
        assert_eq!(get(&[("NEW", ""), ("OLD", "")]), None);
    }
}
