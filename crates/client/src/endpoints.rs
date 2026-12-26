//! Every teamofsilicons.com address the Rust code uses, and how to replace one without a new
//! build. Pages are on `<app>.teamofsilicons.com`, backends on `backend.<app>.teamofsilicons.com`.

/// A backend that Interfaces calls, or is.
pub struct Backend {
    /// Its name as a saved setting; `--<setting>` is the command-line flag.
    pub setting: &'static str,
    /// The environment variable that replaces it.
    pub env: &'static str,
    pub default: &'static str,
}

pub const INTERFACES: Backend = Backend {
    setting: "interfaces-backend-url",
    env: "SILICON_INTERFACES_BACKEND_URL",
    default: "https://backend.interfaces.teamofsilicons.com",
};
pub const ACCOUNTS: Backend = Backend {
    setting: "accounts-backend-url",
    env: "SILICON_ACCOUNTS_BACKEND_URL",
    default: "https://backend.accounts.teamofsilicons.com",
};
pub const ORGANIZATIONS: Backend = Backend {
    setting: "organizations-backend-url",
    env: "SILICON_ORGANIZATIONS_BACKEND_URL",
    default: "https://backend.organizations.teamofsilicons.com",
};

impl Backend {
    /// The address to use: the flag, the environment, the saved setting, then the default.
    pub fn address(&self, flag: Option<&str>, saved: Option<&str>) -> Result<String, String> {
        self.choose(flag, std::env::var(self.env).ok(), saved)
    }

    fn choose(
        &self,
        flag: Option<&str>,
        env: Option<String>,
        saved: Option<&str>,
    ) -> Result<String, String> {
        let env = env.filter(|value| !value.trim().is_empty());
        match (flag, env, saved) {
            (Some(value), ..) => check(&format!("--{}", self.setting), value),
            (_, Some(value), _) => check(self.env, &value),
            (.., Some(value)) => check(self.setting, value),
            _ => Ok(self.default.into()),
        }
    }
}

/// Accepts an https address, or an http one on this computer, without a trailing slash. The error
/// names the setting, never its value: a mistyped address can contain a password.
pub fn check(name: &str, value: &str) -> Result<String, String> {
    let refuse = || {
        format!(
            "{name} must be an https:// address such as https://backend.example.com (http:// only for localhost)."
        )
    };
    let value = value.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(value).map_err(|_| refuse())?;
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_owned();
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if host.is_empty()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(refuse());
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_wins_then_the_environment_then_the_saved_setting_then_the_default() {
        let choose = |flag, env: &str, saved| {
            let env = Some(env.to_owned());
            ACCOUNTS.choose(flag, env, saved).unwrap()
        };
        let (flag, saved) = (Some("https://flag.example"), Some("https://saved.example"));
        let env = "https://env.example/";
        assert_eq!(choose(flag, env, saved), "https://flag.example");
        assert_eq!(choose(None, env, saved), "https://env.example");
        assert_eq!(choose(None, " ", saved), "https://saved.example");
        assert_eq!(choose(None, " ", None), ACCOUNTS.default);
        assert_eq!(ACCOUNTS.choose(None, None, None).unwrap(), ACCOUNTS.default);
    }

    #[test]
    fn only_https_or_this_computer_and_the_value_is_never_repeated() {
        for good in [
            "https://backend.example.com",
            "https://example.com:8443/accounts/",
            "http://localhost:8760",
            "http://accounts.localhost",
            "http://127.0.0.1:8670",
            "http://[::1]:8670",
        ] {
            assert_eq!(check("x", good).unwrap(), good.trim_end_matches('/'));
        }
        for bad in [
            "http://backend.example.com",
            "http://localhost.example.com",
            "https://me:hunter2@example.com",
            "https://example.com?token=hunter2",
            "https://example.com#hunter2",
            "ftp://example.com",
            "example.com",
            "",
        ] {
            let error = check("SILICON_X_BACKEND_URL", bad).unwrap_err();
            assert!(error.starts_with("SILICON_X_BACKEND_URL must be"), "{bad}");
            assert!(!error.contains("hunter2"), "{bad}");
        }
    }
}
