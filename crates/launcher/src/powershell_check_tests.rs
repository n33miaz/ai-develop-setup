use super::*;

const ALIAS: &str = "/u/AppData/Local/Microsoft/WindowsApps";
const PF: &str = "/pf";

fn run(path: &[&str], files: &[&str], with_pf: bool) -> Report {
    let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    check(&Probe {
        path_var: Some(env::join_paths(path).unwrap()),
        program_files: if with_pf {
            vec![PathBuf::from(PF)]
        } else {
            vec![]
        },
        is_file: &|p| files.iter().any(|f| f == p),
    })
}

fn alias_file() -> PathBuf {
    Path::new(ALIAS).join(PWSH)
}

#[test]
fn store_alias_without_program_files_is_reported() {
    let alias = alias_file();
    let report = run(&[ALIAS, "/bin"], &[alias.to_str().unwrap()], true);
    assert_eq!(report.status, Status::StoreAliasOnly);
    assert_eq!(report.path_resolves_to, Some(alias));
    assert!(report.program_files_install.is_none());
}

#[test]
fn program_files_install_makes_it_ready() {
    let alias = alias_file();
    let installed = Path::new(PF).join("PowerShell").join("7").join(PWSH);
    let report = run(
        &[ALIAS],
        &[alias.to_str().unwrap(), installed.to_str().unwrap()],
        true,
    );
    assert_eq!(report.status, Status::Ready);
    assert_eq!(report.program_files_install, Some(installed));
}

#[test]
fn real_pwsh_on_path_is_ready() {
    let real = Path::new("/tools").join(PWSH);
    let alias = alias_file();
    let report = run(
        &[ALIAS, "/tools"],
        &[alias.to_str().unwrap(), real.to_str().unwrap()],
        false,
    );
    assert_eq!(report.status, Status::Ready);
}

#[test]
fn nothing_found_is_reported() {
    assert_eq!(run(&["/bin"], &[], true).status, Status::NotFound);
}

#[test]
fn alias_directory_match_ignores_case() {
    assert!(is_store_alias(Path::new("C:/x/windowsapps/pwsh.exe")));
    assert!(!is_store_alias(Path::new(
        "C:/Program Files/PowerShell/7/pwsh.exe"
    )));
}
