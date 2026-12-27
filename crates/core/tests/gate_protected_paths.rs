//! Protected places are never a target or a destination.

mod common;

use ads_core::gate::{
    AbsPath, ActionPlan, Decision, GatePolicy, HostFacts, OperationRequest as Op, PathError,
    PlanError, PolicyError, Protection, Rule, classify,
};
use common::{
    POSIX_HOME, POSIX_ROOT, WIN_HOME, WIN_ROOT, denied_by, move_to, plan, policy, posix, request,
    win,
};

#[test]
fn target_that_is_the_user_home_is_denied() {
    for op in [
        Op::Delete,
        Op::DeleteRecursive,
        Op::Overwrite,
        Op::CleanUntracked,
    ] {
        denied_by(
            &win(op.clone(), &[WIN_HOME]),
            Rule::Protected(Protection::UserHome),
        );
        denied_by(
            &posix(op, &[POSIX_HOME]),
            Rule::Protected(Protection::UserHome),
        );
    }
    denied_by(
        &win(move_to("C:\\Users\\user-a\\work\\proj\\out"), &[WIN_HOME]),
        Rule::Protected(Protection::UserHome),
    );
    // Other spellings of the same folder.
    for target in [
        "c:/users/USER-A/",
        "C:\\Users\\.\\user-a",
        "C:\\Users\\user-a\\*",
    ] {
        denied_by(
            &win(Op::DeleteRecursive, &[target]),
            Rule::Protected(Protection::UserHome),
        );
    }
    denied_by(
        &posix(Op::DeleteRecursive, &["/home/user-a/*"]),
        Rule::Protected(Protection::UserHome),
    );
}

/// The state of the product (here, an audit database folder inside the work root) is never a
/// target, whatever the spelling or the wildcard, even where the user home rules allow.
#[test]
fn product_state_inside_the_work_root_is_denied() {
    let data = r"C:\Users\user-a\work\proj\data";
    let guarded = |overrides: &str| {
        policy(WIN_HOME, overrides).with_product_paths([AbsPath::parse(data).unwrap()])
    };
    let judge = |op: Op, targets: &[&str], overrides: &str| {
        classify(&plan(op, WIN_ROOT, targets), &guarded(overrides)).unwrap()
    };
    let product = Rule::Protected(Protection::ProductData);
    for overrides in ["", "quarantine_enabled = false"] {
        for target in [
            r"C:\Users\user-a\work\proj\data\audit.db",
            r"c:/users/USER-A/work/proj/./DATA/Audit.db-wal",
            r"C:\Users\user-a\work\proj\data\*.db",
            r"C:\Users\user-a\work\proj\data",
            r"C:\Users\user-a\work\proj\*",
        ] {
            for op in [Op::Delete, Op::DeleteRecursive, Op::Overwrite] {
                denied_by(&judge(op, &[target], overrides), product);
            }
        }
        // Moved away, or something moved into it.
        denied_by(
            &judge(
                move_to(r"C:\Users\user-a\work\proj\out"),
                &[r"C:\Users\user-a\work\proj\data\audit.db"],
                overrides,
            ),
            product,
        );
        denied_by(
            &judge(
                move_to(data),
                &[r"C:\Users\user-a\work\proj\notes.txt"],
                overrides,
            ),
            Rule::DestinationProtected(Protection::ProductData),
        );
    }

    // A folder that only holds the product state is still a work root and a destination.
    let sibling = judge(Op::Delete, &[r"C:\Users\user-a\work\proj\notes.txt"], "");
    assert_eq!(
        sibling.decision(),
        Decision::Allowed,
        "{:?}",
        sibling.findings()
    );
    let into_root = judge(
        move_to(WIN_ROOT),
        &[r"C:\Users\user-a\work\proj\out\notes.txt"],
        "",
    );
    assert_eq!(
        into_root.decision(),
        Decision::Allowed,
        "{:?}",
        into_root.findings()
    );
    // A wildcard whose names may land on the product folder.
    denied_by(
        &judge(
            move_to(WIN_ROOT),
            &[r"C:\Users\user-a\work\proj\out\d*"],
            "",
        ),
        Rule::DestinationProtected(Protection::ProductData),
    );
    // A work root inside the product state denies the whole plan.
    let inside = classify(
        &plan(Op::Delete, data, &[r"C:\Users\user-a\work\proj\data\x"]),
        &guarded("").with_work_roots(vec![AbsPath::parse(data).unwrap()]),
    )
    .unwrap();
    denied_by(&inside, Rule::WorkRootProtected(Protection::ProductData));
    // The list only grows.
    let grown = guarded("").with_product_paths([AbsPath::parse(r"D:\other").unwrap()]);
    assert_eq!(grown.product_paths().len(), 2);
}

#[test]
fn user_home_is_denied_even_as_work_root_or_allowed_root_content() {
    // The session was started in the home folder: the work root itself is protected.
    let verdict = classify(
        &plan(
            Op::DeleteRecursive,
            WIN_HOME,
            &["C:\\Users\\user-a\\Documents"],
        ),
        &policy(WIN_HOME, ""),
    )
    .unwrap();
    denied_by(&verdict, Rule::WorkRootProtected(Protection::UserHome));
}

#[test]
fn user_home_spelled_in_the_other_path_style_is_denied() {
    // `/c/Users/user-a` is how some shells write `C:\Users\user-a`. As text it is a POSIX
    // path that no other rule recognizes, so a whole plan in that style would have passed.
    let policy = policy(WIN_HOME, "quarantine_enabled = false");
    for op in [
        Op::Delete,
        Op::DeleteRecursive,
        Op::Overwrite,
        Op::CleanUntracked,
    ] {
        let verdict = classify(
            &plan(op, "/c/Users/user-a", &["/c/Users/user-a/Documents"]),
            &policy,
        )
        .unwrap();
        denied_by(
            &verdict,
            Rule::WorkRootProtected(Protection::OtherPathStyle),
        );
        assert!(verdict.has(Rule::Protected(Protection::OtherPathStyle)));
    }
    // The same for a target or a destination alone, and the other way around.
    denied_by(
        &win(Op::DeleteRecursive, &["/c/Users/user-a"]),
        Rule::Protected(Protection::OtherPathStyle),
    );
    denied_by(
        &win(move_to("/c/tmp"), &["C:\\Users\\user-a\\work\\proj\\build"]),
        Rule::DestinationProtected(Protection::OtherPathStyle),
    );
    denied_by(
        &posix(Op::DeleteRecursive, &["C:\\work\\proj\\build"]),
        Rule::Protected(Protection::OtherPathStyle),
    );
}

#[test]
fn allowed_root_in_the_other_path_style_is_refused() {
    let refused = GatePolicy::from_toml_str(
        "allowed_roots = ['/c/Users/user-a']",
        &HostFacts {
            user_home: WIN_HOME,
        },
    );
    assert_eq!(
        refused,
        Err(PolicyError::ProtectedAllowedRoot(
            "/c/Users/user-a".to_owned()
        ))
    );
}

#[test]
fn target_that_is_an_ancestor_of_the_user_home_is_denied() {
    denied_by(
        &win(Op::DeleteRecursive, &["C:\\Users"]),
        Rule::Protected(Protection::UserHomeAncestor),
    );
    denied_by(
        &win(Op::Delete, &["C:\\Users\\*"]),
        Rule::Protected(Protection::UserHomeAncestor),
    );
    denied_by(
        &posix(Op::DeleteRecursive, &["/home"]),
        Rule::Protected(Protection::UserHomeAncestor),
    );
    let home = "/data/people/user-a";
    for target in ["/data/people", "/data", "/data/*"] {
        let verdict = classify(
            &plan(Op::DeleteRecursive, "/data/people/user-a/proj", &[target]),
            &policy(home, ""),
        )
        .unwrap();
        denied_by(&verdict, Rule::Protected(Protection::UserHomeAncestor));
    }
}

#[test]
fn drive_root_and_slash_are_denied() {
    for target in ["C:\\", "c:/", "D:\\", "C:\\*", "C:\\?"] {
        denied_by(
            &win(Op::DeleteRecursive, &[target]),
            Rule::Protected(Protection::FilesystemRoot),
        );
    }
    for target in ["/", "/*", "//./"] {
        match ActionPlan::normalize(&request(Op::DeleteRecursive, POSIX_ROOT, &[target])) {
            Ok(plan) => denied_by(
                &classify(&plan, &policy(POSIX_HOME, "")).unwrap(),
                Rule::Protected(Protection::FilesystemRoot),
            ),
            Err(error) => assert_eq!(
                error,
                PlanError::Target {
                    index: 0,
                    error: PathError::DevicePrefix
                }
            ),
        }
    }
}

#[test]
fn system_folders_are_denied() {
    for target in [
        "C:\\Windows",
        "C:\\Windows\\System32\\drivers\\etc",
        "c:\\WINDOWS\\Temp\\x",
        "D:\\Program Files\\tool",
        "C:\\Program Files (x86)",
        "C:\\ProgramData\\tool\\cache",
    ] {
        denied_by(
            &win(Op::Delete, &[target]),
            Rule::Protected(Protection::SystemDir),
        );
    }
    for target in [
        "/etc",
        "/etc/hosts",
        "/usr/local/bin/tool",
        "/var/lib",
        "/bin/*",
    ] {
        denied_by(
            &posix(Op::Overwrite, &[target]),
            Rule::Protected(Protection::SystemDir),
        );
    }
}

#[test]
fn system_folder_is_denied_even_inside_an_allowed_root() {
    // Not reachable through the policy file (a protected allowed root is refused), so the
    // work root is the one that sits in a system folder.
    let verdict = classify(
        &plan(Op::Delete, "/var/work/proj", &["/var/work/proj/build"]),
        &policy(POSIX_HOME, ""),
    )
    .unwrap();
    denied_by(&verdict, Rule::WorkRootProtected(Protection::SystemDir));
    assert!(verdict.has(Rule::Protected(Protection::SystemDir)));
}

#[test]
fn profile_of_another_user_is_denied() {
    denied_by(
        &win(Op::DeleteRecursive, &["C:\\Users\\user-b"]),
        Rule::Protected(Protection::UserProfile),
    );
    denied_by(
        &posix(Op::DeleteRecursive, &["/home/user-b"]),
        Rule::Protected(Protection::UserProfile),
    );
}
