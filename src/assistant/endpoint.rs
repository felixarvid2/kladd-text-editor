//! Det LFS-bygget har installerat: var systemagenten (`goose serve`) lyssnar, hemligheten för att nå den och
//! sekretessreglerna. Allt läses ur /etc/ai/agent.toml (`$AI_AGENT_CONFIG`), samma fil som de andra programmen i
//! bygget använder. Inget läses så länge assistenten är avslagen.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use regex::Regex;

use super::redact::Redactor;
use crate::i18n::t;
use crate::tf;

const DEFAULT_CONFIG: &str = "/etc/ai/agent.toml";
const CLIENT_SECRET: &str = "/etc/ai/client/goose-secret";

pub struct Endpoint {
    pub url: String,
    pub secret: String,
}

fn env(name: &str) -> Option<String> {
    #[cfg(test)]
    if let Some(v) = tests::ENV.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return Some(v.clone());
    }
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn config() -> Result<toml::Table, String> {
    let path = env("AI_AGENT_CONFIG").map_or_else(|| DEFAULT_CONFIG.into(), PathBuf::from);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.parse().map_err(|e: toml::de::Error| format!("{}: {}", path.display(), e.message()))
}

/// `ws://host:port/acp` ur `[goose]`, och hemligheten ur `$AI_ACP_SECRET` eller filen som gruppen ai-users får läsa.
pub fn endpoint() -> Result<Endpoint, String> {
    let (host, port) = goose_address(&config()?)?;
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    Ok(Endpoint { url: format!("ws://{host}:{port}/acp"), secret: secret()? })
}

fn goose_address(config: &toml::Table) -> Result<(String, i64), String> {
    let goose = config.get("goose").and_then(|g| g.as_table());
    let host = match goose.and_then(|g| g.get("host")) {
        None => "127.0.0.1".to_string(),
        Some(v) => v.as_str().ok_or("[goose] host")?.to_string(),
    };
    // Hemligheten skickas okrypterad, så bara till den här datorn.
    if !matches!(host.as_str(), "127.0.0.1" | "::1" | "localhost") {
        return Err(t("Agenten lyssnar inte på den här datorn ([goose] host).").into());
    }
    let port = match goose.and_then(|g| g.get("port")) {
        None => 3284,
        Some(v) => v.as_integer().filter(|p| (1..=65535).contains(p)).ok_or("[goose] port")?,
    };
    Ok((host, port))
}

fn secret() -> Result<String, String> {
    if let Some(s) = env("AI_ACP_SECRET") {
        return Ok(s.trim().to_string());
    }
    std::fs::read_to_string(CLIENT_SECRET).map(|s| s.trim().to_string()).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => {
            t("Du är inte med i gruppen ai-users. Kör sudo usermod -aG ai-users $USER, och logga sedan ut och in.").into()
        }
        ErrorKind::NotFound => t("Systemagenten är inte installerad på den här datorn. Den ingår i LFS-bygget.").into(),
        _ => format!("{CLIENT_SECRET}: {e}"),
    })
}

/// Sekretessreglerna, lästa för varje fråga eftersom de kan ha ändrats. Ett fel betyder att ingenting får skickas.
pub fn redactor() -> Result<Redactor, String> {
    redactor_of(&config()?)
}

fn list(config: &toml::Table, key: &str) -> Result<Option<Vec<String>>, String> {
    match config.get("privacy").and_then(|p| p.get(key)) {
        None => Ok(None),
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(|s| s.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
            .map(Some)
            .ok_or_else(|| tf!("[privacy] {key} måste vara en lista med text.", key = key)),
    }
}

fn redactor_of(config: &toml::Table) -> Result<Redactor, String> {
    let words = |key| list(config, key).map(Option::unwrap_or_default);
    Redactor::new(&words("redact_keys")?, &words("redact_patterns")?)
        .map_err(|p| tf!("[privacy] redact_patterns har en regel som inte går att läsa: {rule}", rule = p))
}

/// Platser vars innehåll agenten aldrig får se: `[privacy] never_read`.
pub struct Private(Vec<Regex>);

/// Gäller när inget annat är inställt, samma som i LFS-bygget.
const NEVER_READ: [&str; 7] = [
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/NetworkManager/system-connections",
    "/etc/ai/credentials",
    "/root",
    "/home/*/.ssh",
    "/home/*/.gnupg",
];

impl Private {
    pub fn load() -> Result<Self, String> {
        Self::of(&config()?)
    }

    fn of(config: &toml::Table) -> Result<Self, String> {
        let places = list(config, "never_read")?.unwrap_or_else(|| NEVER_READ.map(String::from).to_vec());
        places.iter().map(|p| place(p)).collect::<Result<_, _>>().map(Self)
    }

    /// Filen (eller en mapp den ligger i) är undantagen, eller är till hela sitt innehåll en nyckel. Länkar följs.
    pub fn hides(&self, path: &Path) -> bool {
        let real = path.canonicalize().ok();
        [Some(path), real.as_deref()].into_iter().flatten().any(|p| {
            let s = p.to_string_lossy();
            self.0.iter().any(|r| r.is_match(&s)) || p.file_name().is_some_and(|n| is_key_file(&n.to_string_lossy()))
        })
    }
}

/// En plats i never_read och allt i den. Tolkas som i LFS-bygget: `*` står också för flera steg, och `~` är hemmappen.
fn place(pattern: &str) -> Result<Regex, String> {
    let wrong = || tf!("[privacy] never_read har en plats som inte går att läsa: {place}", place = pattern);
    let full = match pattern.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", crate::platform::home_dir().ok_or_else(wrong)?.display())
        }
        _ => pattern.to_string(),
    };
    // Stämmer aldrig med någon sökväg: något annat var menat.
    if !full.is_empty() && !Path::new(&full).has_root() && !full.starts_with('*') {
        return Err(wrong());
    }
    let full = full.trim_end_matches('/');
    let mut re = regex::escape(full);
    if full.contains('*') {
        for (a, b) in [(r"\*", ".*"), (r"\?", "."), (r"\[!", "[^"), (r"\[", "["), (r"\]", "]"), (r"\-", "-")] {
            re = re.replace(a, b);
        }
    }
    Regex::new(&format!(r"(?s)^(?:{re})(?:[/\\].*)?$")).map_err(|_| wrong())
}

/// Filer som oftast är en hemlighet från början till slut.
fn is_key_file(name: &str) -> bool {
    let n = name.to_lowercase();
    let ends = [".pem", ".key", ".kdbx", ".gpg", ".asc", ".p12", ".pfx", ".jks", ".ovpn", ".cred", ".env"];
    let starts = [".env", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".netrc", ".pgpass", ".git-credentials", "credentials"];
    ends.iter().any(|e| n.ends_with(e)) || starts.iter().any(|s| n.starts_with(s))
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    use super::*;

    /// Miljövariabler för proven, så att den riktiga miljön inte rörs.
    pub static ENV: LazyLock<Mutex<HashMap<&'static str, String>>> = LazyLock::new(Default::default);

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn adressen() {
        assert_eq!(goose_address(&table("")).unwrap(), ("127.0.0.1".into(), 3284));
        assert_eq!(goose_address(&table("[goose]\nhost = \"::1\"\nport = 3299\n")).unwrap(), ("::1".into(), 3299));
        for bad in ["port = \"x\"", "port = 70000", "host = \"10.0.0.1\"", "host = 1"] {
            assert!(goose_address(&table(&format!("[goose]\n{bad}\n"))).is_err(), "{bad}");
        }
    }

    #[test]
    fn sekretessregler() {
        let r = redactor_of(&table("[privacy]\nredact_keys = []\nredact_patterns = ['\\b(19|20)?\\d{6}[-+]\\d{4}\\b']\n"));
        assert_eq!(r.unwrap().redact("pnr 19900101-1234."), "pnr [REDACTED].");
        assert!(redactor_of(&table("[privacy]\nredact_patterns = ['(?<=x)y']\n")).is_err());
        assert!(redactor_of(&table("[privacy]\nredact_keys = 'x'\n")).is_err());
    }

    #[test]
    fn undantagna_platser() {
        let p = Private::of(&table("")).unwrap();
        for hidden in ["/etc/shadow", "/root/a.txt", "/home/bo/.ssh/config", "/home/bo/projekt/server.pem", "/srv/.env.local", "/home/bo/id_rsa"] {
            assert!(p.hides(Path::new(hidden)), "{hidden}");
        }
        for open in ["/home/bo/brev.txt", "/rootless/a.txt", "/etc/shadowed", "/home/bo/miljö.md"] {
            assert!(!p.hides(Path::new(open)), "{open}");
        }
        let own = Private::of(&table("[privacy]\nnever_read = ['/a(b)/*.[!t]xt', '/hemligt/']")).unwrap();
        assert!(own.hides(Path::new("/a(b)/x.dxt")) && !own.hides(Path::new("/a(b)/x.txt")));
        assert!(own.hides(Path::new("/hemligt/djupt/x")) && !own.hides(Path::new("/etc/shadow")));
        for bad in ["'x'", "['x']", "[1]", "['/a*[']"] {
            assert!(Private::of(&table(&format!("[privacy]\nnever_read = {bad}"))).is_err(), "{bad}");
        }
    }
}
