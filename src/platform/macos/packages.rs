//! Homebrew package inventory (formulae and casks).

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::MacDetails;
use crate::packages::{Package, PkgSource, SourceTone, Uninstall};
use crate::platform::run_capture;
use crate::scanner::walker::path_size;

const FORMULA: PkgSource = PkgSource {
    name: "brew",
    tone: SourceTone::System,
};
const CASK: PkgSource = PkgSource {
    name: "cask",
    tone: SourceTone::App,
};

pub fn list_installed(d: &MacDetails) -> (Vec<Package>, Vec<String>) {
    let mut pkgs = Vec::new();
    let mut warnings = Vec::new();

    let Some(prefix) = &d.homebrew_prefix else {
        warnings.push("Homebrew not found — no packages to list".into());
        return (pkgs, warnings);
    };
    let brew = prefix.join("bin/brew");
    let Some(out) = run_capture(
        &brew.to_string_lossy(),
        &["info", "--json=v2", "--installed"],
    ) else {
        warnings.push("brew info failed — Homebrew packages skipped".into());
        return (pkgs, warnings);
    };
    let json: Value = match serde_json::from_str(&out) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("couldn't parse brew info output: {e}"));
            return (pkgs, warnings);
        }
    };

    let cellar = prefix.join("Cellar");
    for f in json["formulae"].as_array().into_iter().flatten() {
        if let Some(p) = formula(f, &cellar, &brew) {
            pkgs.push(p);
        }
    }
    let caskroom = prefix.join("Caskroom");
    for c in json["casks"].as_array().into_iter().flatten() {
        if let Some(p) = cask(c, &caskroom, &brew) {
            pkgs.push(p);
        }
    }
    (pkgs, warnings)
}

fn formula(f: &Value, cellar: &Path, brew: &Path) -> Option<Package> {
    let name = f["name"].as_str()?;
    let installed = f["installed"].as_array()?;
    let version = installed.last()?["version"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let on_request = installed
        .iter()
        .any(|i| i["installed_on_request"].as_bool().unwrap_or(false));
    let desc = f["desc"].as_str().unwrap_or("");
    Some(Package {
        id: format!("brew:{name}"),
        name: name.to_string(),
        uninstall_ref: name.to_string(),
        version,
        // `brew uninstall` removes every installed version.
        size: path_size(&cellar.join(name)),
        description: if on_request {
            desc.to_string()
        } else {
            format!("(dependency) {desc}")
        },
        source: FORMULA,
        essential: false,
        uninstall: Some(Uninstall::new(
            &brew.to_string_lossy(),
            &["uninstall", name],
            false,
        )),
        purge_leftovers: true,
    })
}

fn cask(c: &Value, caskroom: &Path, brew: &Path) -> Option<Package> {
    let token = c["token"].as_str()?;
    let name = c["name"]
        .as_array()
        .and_then(|n| n.first())
        .and_then(Value::as_str)
        .unwrap_or(token);
    // Most of a cask's footprint is the .app it moved into /Applications;
    // the Caskroom only keeps metadata (and, for some casks, the payload).
    let mut size = path_size(&caskroom.join(token));
    for app in cask_apps(c) {
        size += path_size(&app);
    }
    Some(Package {
        id: format!("cask:{token}"),
        name: name.to_string(),
        uninstall_ref: token.to_string(),
        version: c["installed"].as_str().unwrap_or("").to_string(),
        size,
        description: c["desc"].as_str().unwrap_or(token).to_string(),
        source: CASK,
        essential: false,
        uninstall: Some(Uninstall::new(
            &brew.to_string_lossy(),
            &["uninstall", "--cask", token],
            false,
        )),
        // App data lives under bundle-id paths Silt can't match by name;
        // `brew uninstall --zap` is the right tool and is left to the user.
        purge_leftovers: false,
    })
}

/// `/Applications/<X>.app` paths from a cask's `app` artifacts.
fn cask_apps(c: &Value) -> Vec<PathBuf> {
    let mut apps = Vec::new();
    for artifact in c["artifacts"].as_array().into_iter().flatten() {
        for entry in artifact["app"].as_array().into_iter().flatten() {
            let target = entry
                .as_str()
                .map(String::from)
                .or_else(|| entry["target"].as_str().map(String::from));
            if let Some(t) = target {
                let p = PathBuf::from(&t);
                apps.push(if p.is_absolute() {
                    p
                } else {
                    PathBuf::from("/Applications").join(p)
                });
            }
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_formula_and_cask_json() {
        let json: Value = serde_json::from_str(
            r#"{
              "formulae": [{"name": "ripgrep", "desc": "Search tool",
                "installed": [{"version": "14.1.0", "installed_on_request": true}]},
                {"name": "pcre2", "desc": "Regex",
                "installed": [{"version": "10.4", "installed_on_request": false}]}],
              "casks": [{"token": "firefox", "name": ["Firefox"], "desc": "Browser",
                "installed": "130.0", "artifacts": [{"app": ["Firefox.app"]}, {"zap": []}]}]
            }"#,
        )
        .unwrap();
        let brew = Path::new("/opt/homebrew/bin/brew");
        let rg = formula(&json["formulae"][0], Path::new("/nonexistent"), brew).unwrap();
        assert_eq!(rg.id, "brew:ripgrep");
        assert_eq!(rg.version, "14.1.0");
        assert_eq!(rg.description, "Search tool");
        assert_eq!(
            rg.uninstall_command().unwrap().1,
            vec!["uninstall".to_string(), "ripgrep".into()]
        );
        let dep = formula(&json["formulae"][1], Path::new("/nonexistent"), brew).unwrap();
        assert!(dep.description.starts_with("(dependency)"));

        let ff = cask(&json["casks"][0], Path::new("/nonexistent"), brew).unwrap();
        assert_eq!(ff.name, "Firefox");
        assert_eq!(ff.uninstall_ref, "firefox");
        assert!(!ff.needs_root());
        assert_eq!(
            cask_apps(&json["casks"][0]),
            vec![PathBuf::from("/Applications/Firefox.app")]
        );
    }
}
