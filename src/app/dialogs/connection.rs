//! The connection fields a dialog shows, the CVSROOT they build, and the password a
//! pserver login needs. A password written into a pasted root is pulled out here so it
//! never reaches the console, the recent-root list, or the settings file.

use cvsdesk::cvs_client::root::{Method, Root};
use cvsdesk::entries::{self, ConnKind};

/// The connection fields a dialog shows instead of a typed CVSROOT.
///
/// The fields are the source of truth; [`Self::root`] builds the text cvs receives. A root
/// the fields cannot reproduce exactly (a proxy, an unsupported method, a password) is kept
/// in `raw_mode`, so a pasted string is never silently rewritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConnectionForm {
    pub kind: ConnKind,
    pub user: String,
    pub host: String,
    pub port: String,
    pub path: String,
    /// The text edited under Advanced. It is the source of truth while `raw_mode` is set.
    pub raw: String,
    pub raw_mode: bool,
}

impl Default for ConnectionForm {
    fn default() -> Self {
        Self {
            kind: ConnKind::Pserver,
            user: String::new(),
            host: String::new(),
            port: String::new(),
            path: String::new(),
            raw: String::new(),
            raw_mode: false,
        }
    }
}

impl ConnectionForm {
    pub(crate) fn from_root(root: &str) -> Self {
        let mut form = Self::default();
        form.set_root(root);
        form
    }

    /// Read `root` into the fields. A root the fields cannot build back exactly keeps its
    /// text in `raw_mode` instead of losing the part the fields do not carry.
    pub(crate) fn set_root(&mut self, root: &str) {
        let text = normalize_root(root);
        if text.is_empty() {
            *self = Self::default();
            return;
        }
        self.set_fields(&text);
        self.raw = text.clone();
        self.raw_mode = !self.kind.is_supported() || self.built() != text;
    }

    fn set_fields(&mut self, root: &str) {
        let (kind, user, host, port, path) = entries::parse_cvsroot(root);
        self.kind = kind;
        self.user = user;
        self.host = host;
        self.port = port;
        self.path = path;
    }

    /// The root the command runs against. Empty until the fields name a connection.
    pub(crate) fn root(&self) -> String {
        if self.raw_mode {
            return normalize_root(&self.raw);
        }
        if self.is_empty() {
            return String::new();
        }
        self.built()
    }

    /// The root when the fields are ready to run, without a warning for the user.
    pub(crate) fn root_if_ready(&self) -> Option<String> {
        self.problem().is_none().then(|| self.root())
    }

    /// What the fields still need, or why the connection cannot run.
    pub(crate) fn problem(&self) -> Option<String> {
        if self.is_empty() {
            return Some("Enter a repository connection.".to_string());
        }
        if self.raw_mode {
            let raw = normalize_root(&self.raw);
            let root = match Root::parse(&raw) {
                Ok(root) => root,
                Err(error) => return Some(error.to_string()),
            };
            if !root.method.is_supported() {
                return Some(format!(
                    "{} connections are not supported; use pserver or ext.",
                    root.method.token()
                ));
            }
            if root.proxy.is_some() {
                return Some("Proxy connections are not supported yet.".to_string());
            }
            return None;
        }
        if !self.kind.is_supported() {
            return Some(format!(
                "{} connections are not supported; use pserver or ext.",
                self.kind.token()
            ));
        }
        if self.host.trim().is_empty() {
            return Some("Enter the host address.".to_string());
        }
        if self.path.trim().is_empty() {
            return Some("Enter the repository path.".to_string());
        }
        if self.kind != ConnKind::Ext && !self.port.trim().is_empty() {
            match self.port.trim().parse::<u16>() {
                Ok(port) if port > 0 => {}
                _ => return Some("Enter a port between 1 and 65535.".to_string()),
            }
        }
        None
    }

    /// True when no field names any part of a connection.
    pub(crate) fn is_empty(&self) -> bool {
        if self.raw_mode {
            return self.raw.trim().is_empty();
        }
        self.host.trim().is_empty()
            && self.user.trim().is_empty()
            && self.port.trim().is_empty()
            && self.path.trim().is_empty()
    }

    /// Whether the connection takes a pserver password.
    pub(crate) fn uses_password(&self) -> bool {
        if self.is_empty() {
            return false;
        }
        if self.raw_mode {
            return is_pserver(&self.raw);
        }
        self.kind == ConnKind::Pserver
    }

    /// Whether the raw text itself carries a password, so Login can run without the field.
    pub(crate) fn has_embedded_password(&self) -> bool {
        self.raw_mode && has_password(&self.raw)
    }

    /// Make the raw CVSROOT the source of truth, starting from the fields.
    pub(crate) fn use_raw(&mut self) {
        if !self.raw_mode {
            self.raw = self.root();
            self.raw_mode = true;
        }
    }

    /// Read the raw text back into the fields and return a password it carried, if any.
    pub(crate) fn use_fields(&mut self) -> Option<String> {
        let raw = normalize_root(&self.raw);
        if raw.is_empty() {
            *self = Self::default();
            return None;
        }
        let (root, password) = split_root(&raw);
        self.set_fields(&root);
        self.raw_mode = false;
        password
    }

    fn built(&self) -> String {
        let port = if self.kind == ConnKind::Ext {
            ""
        } else {
            self.port.trim()
        };
        entries::build_cvsroot(
            self.kind,
            self.user.trim(),
            self.host.trim(),
            port,
            self.path.trim(),
            None,
        )
    }
}

/// A root written without its leading colon, the way WinCVS and some sites print it, is
/// still a root. A bare Windows path keeps its drive letter and is left alone.
fn normalize_root(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with(':') {
        return raw.to_string();
    }
    let Some((token, _)) = raw.split_once(':') else {
        return raw.to_string();
    };
    if ConnKind::from_token(token).is_some() {
        format!(":{raw}")
    } else {
        raw.to_string()
    }
}

/// The root to run with, and the password typed into it, if any.
pub(super) fn split_root(raw: &str) -> (String, Option<String>) {
    let raw = raw.trim();
    let cleaned = cvsdesk::entries::clean_root(raw);
    match Root::parse(raw) {
        Ok(root) if cleaned == root.key => {
            let password = matches!(root.method, Method::Pserver)
                .then_some(root.password)
                .flatten();
            (root.key, password)
        }
        _ => (cleaned, None),
    }
}

/// The password to use for a root: the dialog's field when it has one, otherwise the one
/// typed into the root itself.
pub(super) fn password_for(root: &str, field: &str) -> (String, Option<String>) {
    let (key, embedded) = split_root(root);
    let typed = field.trim();
    let password = if typed.is_empty() {
        embedded
    } else {
        // A password may contain spaces; only the emptiness check trims.
        Some(field.to_string())
    };
    (key, password)
}

/// Whether a root uses the pserver method, for the password field and its hint.
pub(super) fn is_pserver(root: &str) -> bool {
    let root = root.trim();
    if root.to_ascii_lowercase().starts_with("pserver:") {
        // A root written without its leading colon: the client reads it as a local path,
        // but the window should still offer the password field.
        return true;
    }
    match Root::parse(root) {
        Ok(root) => matches!(root.method, Method::Pserver),
        Err(_) => root.starts_with(":pserver:"),
    }
}

/// Whether the root text itself carries a password, even when the rest is malformed.
pub(super) fn has_password(root: &str) -> bool {
    let root = root.trim();
    cvsdesk::entries::clean_root(root) != root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_typed_into_the_root_is_pulled_out() {
        let (root, password) = split_root(":pserver:ann:secret@host:/repo");
        assert_eq!(root, ":pserver:ann@host:/repo");
        assert_eq!(password.as_deref(), Some("secret"));
    }

    #[test]
    fn surrounding_space_does_not_hide_the_password() {
        let (root, password) = split_root("  :pserver:ann:secret@host:/repo  ");
        assert_eq!(root, ":pserver:ann@host:/repo");
        assert_eq!(password.as_deref(), Some("secret"));
        assert!(is_pserver("  :pserver:ann@host:/repo  "));
    }

    #[test]
    fn the_password_field_wins_over_the_root() {
        let (root, password) = password_for(":pserver:ann:secret@host:/repo", "typed");
        assert_eq!(root, ":pserver:ann@host:/repo");
        assert_eq!(password.as_deref(), Some("typed"));
    }

    #[test]
    fn a_password_keeps_its_spaces() {
        let (_, password) = password_for(":pserver:ann@host:/repo", " secret ");
        assert_eq!(password.as_deref(), Some(" secret "));
    }

    #[test]
    fn a_non_pserver_root_has_no_password_to_use() {
        let (root, password) = split_root(":ext:ann:secret@host:/repo");
        assert_eq!(root, ":ext:ann@host:/repo");
        assert_eq!(password, None);
    }

    #[test]
    fn a_malformed_root_password_is_redacted_before_a_command() {
        let (root, password) = split_root(":pserver:ann:secret@host");
        assert_eq!(root, ":pserver:ann@host");
        assert_eq!(password, None);
        assert!(has_password(":pserver:ann:secret@host"));
        assert!(!has_password(":pserver:ann@host:/repo"));
    }

    #[test]
    fn a_root_without_its_leading_colon_is_redacted_before_a_command() {
        let (root, password) = split_root("pserver:ann:secret@host:/repo");
        assert_eq!(root, "pserver:ann@host:/repo");
        assert_eq!(password, None);
        assert!(is_pserver("pserver:ann@host:/repo"));
        assert!(has_password("pserver:ann:secret@host:/repo"));
    }

    #[test]
    fn an_empty_root_is_not_a_pserver_root() {
        assert!(!is_pserver(""));
        assert!(is_pserver(":pserver:ann@host:/repo"));
    }

    #[test]
    fn a_root_fills_the_connection_fields() {
        let form = ConnectionForm::from_root(":pserver:ann@host:2402:/repo");
        assert_eq!(form.kind, ConnKind::Pserver);
        assert_eq!(form.user, "ann");
        assert_eq!(form.host, "host");
        assert_eq!(form.port, "2402");
        assert_eq!(form.path, "/repo");
        assert!(!form.raw_mode);
        assert_eq!(form.root(), ":pserver:ann@host:2402:/repo");
        assert!(form.problem().is_none());
    }

    #[test]
    fn an_empty_form_has_no_root_and_asks_for_a_connection() {
        let form = ConnectionForm::default();
        assert!(form.is_empty());
        assert_eq!(form.root(), "");
        assert!(form.root_if_ready().is_none());
        assert!(form.problem().unwrap().contains("connection"));
        assert!(!form.uses_password());
    }

    #[test]
    fn the_fields_build_a_root() {
        let mut form = ConnectionForm::default();
        form.host = "host".into();
        form.user = "ann".into();
        form.path = "/repo".into();
        assert_eq!(form.root(), ":pserver:ann@host:/repo");
        assert_eq!(
            form.root_if_ready().as_deref(),
            Some(":pserver:ann@host:/repo")
        );
    }

    #[test]
    fn a_root_without_its_leading_colon_is_read_as_pserver() {
        let form = ConnectionForm::from_root("pserver:ann@host:/repo");
        assert_eq!(form.kind, ConnKind::Pserver);
        assert_eq!(form.root(), ":pserver:ann@host:/repo");
        assert!(form.problem().is_none());
    }

    #[test]
    fn only_pserver_and_ext_offer_a_password() {
        assert!(ConnectionForm::from_root(":pserver:ann@host:/repo").uses_password());
        assert!(!ConnectionForm::from_root(":ext:ann@host:/repo").uses_password());
        assert!(!ConnectionForm::default().uses_password());
    }

    #[test]
    fn a_root_the_fields_cannot_reproduce_opens_in_raw_mode() {
        let form = ConnectionForm::from_root(":pserver:proxy=proxyhost:8080:ann@host:/repo");
        assert!(form.raw_mode);
        assert_eq!(form.root(), ":pserver:proxy=proxyhost:8080:ann@host:/repo");
        assert!(form.problem().unwrap().contains("Proxy"));
    }

    #[test]
    fn an_unsupported_method_is_reported() {
        let form = ConnectionForm::from_root(":kserver:ann@host:/repo");
        assert!(form.raw_mode);
        assert!(form.problem().unwrap().contains("kserver"));
    }

    #[test]
    fn leaving_raw_mode_reads_the_fields_and_keeps_the_embedded_password() {
        let mut form = ConnectionForm::default();
        form.raw = ":pserver:ann:secret@host:/repo".into();
        form.raw_mode = true;
        let password = form.use_fields();
        assert_eq!(password.as_deref(), Some("secret"));
        assert!(!form.raw_mode);
        assert_eq!(form.user, "ann");
        assert_eq!(form.root(), ":pserver:ann@host:/repo");
        assert!(form.problem().is_none());
    }

    #[test]
    fn leaving_an_empty_raw_field_returns_the_default_form() {
        let mut form = ConnectionForm::default();
        form.use_raw();
        assert!(form.raw_mode);
        let password = form.use_fields();
        assert!(password.is_none());
        assert!(!form.raw_mode);
        assert_eq!(form.kind, ConnKind::Pserver);
        assert!(form.is_empty());
    }

    #[test]
    fn entering_raw_mode_starts_from_the_fields() {
        let mut form = ConnectionForm::default();
        form.host = "host".into();
        form.user = "ann".into();
        form.path = "/repo".into();
        form.use_raw();
        assert!(form.raw_mode);
        assert_eq!(form.raw, ":pserver:ann@host:/repo");
    }

    #[test]
    fn a_bad_port_is_reported_before_a_command_runs() {
        let mut form = ConnectionForm::from_root(":pserver:ann@host:/repo");
        form.port = "x".into();
        assert!(form.problem().unwrap().contains("port"));
        form.port = "70000".into();
        assert!(form.problem().is_some());
    }

    #[test]
    fn ext_does_not_use_a_port() {
        let mut form = ConnectionForm::from_root(":ext:ann@host:/repo");
        form.port = "2401".into();
        assert_eq!(form.root(), ":ext:ann@host:/repo");
        assert!(form.problem().is_none());
    }

    #[test]
    fn a_missing_host_or_path_is_named() {
        let mut form = ConnectionForm::default();
        form.path = "/repo".into();
        assert!(form.problem().unwrap().contains("host"));
        form.host = "host".into();
        form.path.clear();
        assert!(form.problem().unwrap().contains("path"));
    }

    #[test]
    fn a_password_bearing_root_is_cleaned_when_the_fields_take_over() {
        let mut form = ConnectionForm::from_root(":pserver:ann:secret@host:/repo");
        let password = form.use_fields();
        assert_eq!(password.as_deref(), Some("secret"));
        assert_eq!(form.root(), ":pserver:ann@host:/repo");
    }
}
