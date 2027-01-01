use super::*;
use crate::organize::OrganizeError;
use crate::organize_startup::OrganizeConfig;
use crate::tool_launcher::Workdir;
use ads_core::organize::PlanError;

fn plain(path: &Path) -> PathBuf {
    let text = path.to_str().unwrap();
    text.strip_prefix(r"\\?\").unwrap_or(text).into()
}

#[test]
fn startup_service_fences_product_state_profiles_and_unavailable_folders() {
    let mut fixture = LocalFixture::new();
    fixture
        .root
        .directories
        .extend(["work/profile", "work", "gone"].map(|name| fixture.root.path.join(name)));
    let at = |name: &str| plain(&fixture.root.path.join(name));
    for folder in ["work/profile", "gone"] {
        fs::create_dir_all(at(folder)).unwrap();
    }
    fs::write(at("work/photo.jpg"), b"jpeg").unwrap();
    let link = at("profile-link");
    link_folder(&link, &at("work/profile"));
    let (log, _ids) = fixture.open().unwrap();
    let workdir = |name: &str, unavailable| Workdir {
        path: at(name),
        unavailable,
    };
    let setup = |text: &str| {
        OrganizeConfig::from_toml_str(text)
            .unwrap()
            .with_profiles(vec![link.clone()])
    };

    let workdirs = [
        workdir("work", false),
        workdir("vault", false),
        workdir("gone", true),
    ];
    let off = setup("").service(&log, &workdirs).unwrap();
    let on = setup("file_organization_enabled = true")
        .service(&log, &workdirs)
        .unwrap();
    unlink_folder(&link);
    assert!(off.is_none());
    let service = on.unwrap();

    let refusal = |name: &str| match service.dry_run(&at(name)) {
        Err(OrganizeError::Plan(error)) => error,
        other => panic!("{name}: {other:?}"),
    };
    // The link names a folder inside `work`, so neither may be organized.
    assert!(matches!(refusal("work"), PlanError::RootIsCliConfig));
    assert!(matches!(
        refusal("work/profile"),
        PlanError::RootIsCliConfig
    ));
    assert!(matches!(refusal("vault"), PlanError::RootProtected(_)));
    assert!(matches!(
        refusal("gone"),
        PlanError::RootOutsideAllowedRoots
    ));

    let unfenced = OrganizeConfig::from_toml_str("file_organization_enabled = true")
        .unwrap()
        .with_profiles(Vec::new())
        .service(&log, &workdirs)
        .unwrap()
        .unwrap();
    let plan = unfenced.dry_run(&at("work")).unwrap();
    assert_eq!(plan.into_fields().moves.into_vec().len(), 1);
}

#[test]
fn a_profile_folder_that_cannot_be_resolved_refuses_the_service() {
    let fixture = LocalFixture::new();
    let (log, _ids) = fixture.open().unwrap();
    let refused = OrganizeConfig::from_toml_str("file_organization_enabled = true")
        .unwrap()
        .with_profiles(vec!["relative/profile".into()])
        .service(&log, &[])
        .err();
    assert_eq!(
        refused,
        Some("an account profile folder cannot be resolved")
    );
}
