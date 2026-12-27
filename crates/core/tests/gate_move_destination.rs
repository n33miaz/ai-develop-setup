//! The destination of a move, and the entries the move creates in it.

mod common;

use ads_core::gate::{Decision, Protection, Rule, Verdict, classify};
use common::{
    POSIX_HOME, POSIX_ROOT, WIN_HOME, WIN_ROOT, denied_by, move_to, needs_approval_by, plan,
    policy, posix, win,
};

#[test]
fn move_destination_is_judged_too() {
    let target = ["C:\\Users\\user-a\\work\\proj\\build"];
    denied_by(
        &win(move_to("D:\\elsewhere"), &target),
        Rule::DestinationOutsideAllowedRoots,
    );
    denied_by(
        &win(move_to("C:\\Windows\\Temp"), &target),
        Rule::DestinationProtected(Protection::SystemDir),
    );
    denied_by(
        &win(move_to(WIN_HOME), &target),
        Rule::DestinationProtected(Protection::UserHome),
    );
    denied_by(
        &win(
            move_to("C:\\Users\\user-a\\work\\proj\\build\\old"),
            &target,
        ),
        Rule::DestinationInsideTarget,
    );
    denied_by(
        &win(move_to("C:\\Users\\user-a\\work\\proj\\build"), &target),
        Rule::DestinationInsideTarget,
    );
    assert_eq!(
        win(move_to("C:\\Users\\user-a\\work\\proj\\old"), &target).decision(),
        Decision::Allowed
    );
    assert_eq!(
        win(
            move_to(WIN_ROOT),
            &["C:\\Users\\user-a\\work\\proj\\out\\build"]
        )
        .decision(),
        Decision::Allowed
    );

    let policy = policy(WIN_HOME, "allowed_roots = ['D:\\cache']");
    let verdict = classify(&plan(move_to("D:\\cache"), WIN_ROOT, &target), &policy).unwrap();
    needs_approval_by(&verdict, Rule::DestinationOutsideWorkRoot);
}

/// The destination is the folder that receives the targets. What the move creates or replaces
/// is `destination/name of the target`, and that entry goes through the deny rules as well.
#[test]
fn entry_a_move_creates_in_its_destination_is_judged_too() {
    let entry = |verdict: &Verdict, rule: Rule, subject: &str| {
        denied_by(verdict, rule);
        let found = verdict
            .findings()
            .iter()
            .any(|finding| finding.rule == rule && finding.subject == subject);
        assert!(found, "{rule:?} on {subject}: {:?}", verdict.findings());
    };

    // Onto the work root: `/work/other/proj` moved into `/work` lands on `/work/proj`.
    let policy = policy(POSIX_HOME, "allowed_roots = ['/work']");
    let verdict = classify(
        &plan(move_to("/work"), "/work/proj", &["/work/other/proj"]),
        &policy,
    )
    .unwrap();
    entry(&verdict, Rule::DestinationEntryReserved, "/work/proj");
    // The same with another case, and onto a folder that holds the work root.
    let verdict = classify(
        &plan(move_to("/work"), "/work/proj", &["/work/other/PROJ"]),
        &policy,
    )
    .unwrap();
    entry(&verdict, Rule::DestinationEntryReserved, "/work/PROJ");
    let nested = common::policy(POSIX_HOME, "allowed_roots = ['/data']");
    let verdict = classify(
        &plan(move_to("/data"), "/data/work/proj", &["/data/tmp/work"]),
        &nested,
    )
    .unwrap();
    entry(&verdict, Rule::DestinationEntryReserved, "/data/work");

    // Onto an allowed root, and onto the quarantine folder or a folder that holds it.
    let roots = common::policy(POSIX_HOME, "allowed_roots = ['/work/proj/old/data']");
    let verdict = classify(
        &plan(
            move_to("/work/proj/old"),
            "/work/proj",
            &["/work/proj/data"],
        ),
        &roots,
    )
    .unwrap();
    entry(
        &verdict,
        Rule::DestinationEntryReserved,
        "/work/proj/old/data",
    );
    let verdict = posix(
        move_to("/home/user-a/work/proj"),
        &["/home/user-a/work/proj/tmp/.ads"],
    );
    entry(
        &verdict,
        Rule::DestinationEntryReserved,
        "/home/user-a/work/proj/.ads",
    );
    let verdict = posix(
        move_to("/home/user-a/work/proj/.ads"),
        &["/home/user-a/work/proj/tmp/quarantine"],
    );
    entry(
        &verdict,
        Rule::DestinationEntryReserved,
        "/home/user-a/work/proj/.ads/quarantine",
    );

    // Onto one of the targets: itself (a move to where it already is) or another one.
    let verdict = posix(
        move_to("/home/user-a/work/proj"),
        &["/home/user-a/work/proj/build"],
    );
    entry(
        &verdict,
        Rule::DestinationInsideTarget,
        "/home/user-a/work/proj/build",
    );
    let verdict = posix(
        move_to("/home/user-a/work/proj/a"),
        &["/home/user-a/work/proj/a/b", "/home/user-a/work/proj/b"],
    );
    entry(
        &verdict,
        Rule::DestinationInsideTarget,
        "/home/user-a/work/proj/a/b",
    );

    // A wildcard names no entry: any child of the destination it may name counts.
    let verdict = posix(
        move_to("/home/user-a/work/proj"),
        &["/home/user-a/work/proj/tmp/*"],
    );
    entry(
        &verdict,
        Rule::DestinationEntryReserved,
        "/home/user-a/work/proj/.ads",
    );
    for may_name in ["?ADS", ".a*", "*s"] {
        let target = format!("/home/user-a/work/proj/tmp/{may_name}");
        let verdict = posix(move_to("/home/user-a/work/proj"), &[&target]);
        denied_by(&verdict, Rule::DestinationEntryReserved);
    }
    // One that cannot name it is not held back, nor is the same move with quarantine off.
    for cannot in ["*.log", "?", "ads*"] {
        let target = format!("/home/user-a/work/proj/tmp/{cannot}");
        let verdict = posix(move_to("/home/user-a/work/proj"), &[&target]);
        assert_eq!(verdict.decision(), Decision::Allowed, "{cannot}");
    }
    let off = common::policy(POSIX_HOME, "quarantine_enabled = false");
    let asked = plan(
        move_to(POSIX_ROOT),
        POSIX_ROOT,
        &["/home/user-a/work/proj/tmp/.a*"],
    );
    assert_eq!(
        classify(&asked, &off).unwrap().decision(),
        Decision::Allowed
    );
    // With quarantine off, `tmp/*` into the parent of `tmp` is still held back: the wildcard
    // may name `tmp` itself, the very folder it ranges over.
    let asked = plan(
        move_to(POSIX_ROOT),
        POSIX_ROOT,
        &["/home/user-a/work/proj/tmp/*"],
    );
    entry(
        &classify(&asked, &off).unwrap(),
        Rule::DestinationInsideTarget,
        "/home/user-a/work/proj/tmp",
    );

    // An entry beside all of that is the plain move it always was.
    let verdict = posix(
        move_to("/home/user-a/work/proj/old"),
        &["/home/user-a/work/proj/build"],
    );
    assert_eq!(verdict.decision(), Decision::Allowed);
    assert!(verdict.findings().is_empty());
}

/// A wildcard target names no entry, so the literal check "the entry lands on a target" did
/// not run for it: one wildcard could create, in the destination, the very folder another
/// target of the same move ranges over. Any child of the destination the wildcard may name
/// is checked against the folder of every target; when it may name it, the plan is denied.
#[test]
fn wildcard_that_may_create_the_folder_of_another_target_is_denied() {
    let on = |verdict: &Verdict, subject: &str| {
        denied_by(verdict, Rule::DestinationInsideTarget);
        let found = verdict.findings().iter().any(|finding| {
            finding.rule == Rule::DestinationInsideTarget && finding.subject == subject
        });
        assert!(found, "{subject}: {:?}", verdict.findings());
    };
    let judge = |destination: &str, targets: &[&str]| {
        classify(
            &plan(move_to(destination), "/work/proj", targets),
            &policy(POSIX_HOME, ""),
        )
        .unwrap()
    };

    // The example of the review: `tmp/*` may create `out/a`, which `out/a/*` ranges over.
    let verdict = judge(
        "/work/proj/out",
        &["/work/proj/tmp/*", "/work/proj/out/a/*"],
    );
    on(&verdict, "/work/proj/out/a");
    // The other target may be a literal one, deeper, or spelled in another case, and the
    // wildcard may be any that can name the child of the destination on the way to it.
    for (wildcard, other) in [
        ("/work/proj/tmp/*", "/work/proj/out/a"),
        ("/work/proj/tmp/*", "/work/proj/out/a/b/c.txt"),
        ("/work/proj/tmp/?", "/work/proj/out/a/*"),
        ("/work/proj/tmp/A*", "/work/proj/out/a/*"),
    ] {
        on(
            &judge("/work/proj/out", &[wildcard, other]),
            "/work/proj/out/a",
        );
    }
    on(
        &judge(
            "/work/proj/out",
            &["/work/proj/tmp/a*", "/work/proj/out/A/x"],
        ),
        "/work/proj/out/A",
    );
    // The folder the wildcard itself ranges over counts: `out/a/*` into `out` may hold an
    // `a`, which would land on `out/a`.
    on(
        &judge("/work/proj/out", &["/work/proj/out/a/*"]),
        "/work/proj/out/a",
    );
    // A literal target is checked both ways: its entry on a target, inside one or holding one.
    on(
        &judge(
            "/work/proj/out",
            &["/work/proj/tmp/a", "/work/proj/out/a/b/c.txt"],
        ),
        "/work/proj/out/a",
    );

    // A wildcard that cannot name that child is the plain move, and so is one whose
    // destination holds no folder of a target.
    for (wildcard, other) in [
        ("/work/proj/tmp/*.log", "/work/proj/out/a/*.txt"),
        ("/work/proj/tmp/b*", "/work/proj/out/a/*.txt"),
        ("/work/proj/tmp/??", "/work/proj/out/a/*.txt"),
        ("/work/proj/tmp/*", "/work/proj/src/a/*"),
    ] {
        let verdict = judge("/work/proj/out", &[wildcard, other]);
        assert_eq!(
            verdict.decision(),
            Decision::Allowed,
            "{wildcard} and {other}: {:?}",
            verdict.findings()
        );
    }
    // Judged again, a denied plan stays denied for the same reason.
    let again = classify(verdict.plan(), &policy(POSIX_HOME, "")).unwrap();
    assert_eq!(again.findings(), verdict.findings());
}

/// The same overlap in Windows paths, where the case of a name does not tell folders apart
/// and both separators are read.
#[test]
fn wildcard_that_may_create_the_folder_of_another_target_is_denied_on_windows() {
    let root = "C:\\work\\proj";
    let judge = |destination: &str, targets: &[&str]| {
        classify(
            &plan(move_to(destination), root, targets),
            &policy(WIN_HOME, ""),
        )
        .unwrap()
    };
    let on = |verdict: &Verdict, subject: &str| {
        denied_by(verdict, Rule::DestinationInsideTarget);
        let found = verdict.findings().iter().any(|finding| {
            finding.rule == Rule::DestinationInsideTarget && finding.subject == subject
        });
        assert!(found, "{subject}: {:?}", verdict.findings());
    };

    // The example of the review: `tmp\*` may create `out\a`, which `out\a\*` ranges over.
    let verdict = judge(
        "C:\\work\\proj\\out",
        &["C:\\work\\proj\\tmp\\*", "C:\\work\\proj\\out\\a\\*"],
    );
    on(&verdict, "C:\\work\\proj\\out\\a");
    // Another case of the destination, of the other target or of the wildcard, forward
    // slashes, a literal or deeper target: the same folder, the same answer.
    for (destination, wildcard, other, entry) in [
        (
            "c:\\WORK\\Proj\\OUT",
            "C:\\work\\proj\\tmp\\*",
            "C:\\work\\proj\\out\\a\\*",
            "C:\\WORK\\Proj\\OUT\\a",
        ),
        (
            "C:\\work\\proj\\out",
            "C:\\work\\proj\\tmp\\*",
            "C:\\Work\\Proj\\Out\\A\\x.txt",
            "C:\\work\\proj\\out\\A",
        ),
        (
            "C:\\work\\proj\\out",
            "C:\\work\\proj\\tmp\\A?",
            "C:\\work\\proj\\out\\ab\\c\\d.txt",
            "C:\\work\\proj\\out\\ab",
        ),
        (
            "C:/work/proj/out",
            "C:/work/proj/tmp/*",
            "c:/work/proj/out/a",
            "C:\\work\\proj\\out\\a",
        ),
    ] {
        on(&judge(destination, &[wildcard, other]), entry);
    }
    // The folder the wildcard itself ranges over, and a literal entry that holds a target.
    on(
        &judge("C:\\work\\proj\\out", &["C:\\work\\proj\\OUT\\a\\*"]),
        "C:\\work\\proj\\out\\a",
    );
    on(
        &judge(
            "C:\\work\\proj\\out",
            &["C:\\work\\proj\\tmp\\A", "C:\\work\\proj\\out\\a\\b\\c.txt"],
        ),
        "C:\\work\\proj\\out\\A",
    );

    // A wildcard that cannot name that child, or a destination that holds no folder of a
    // target (another drive included), is the plain move.
    for (wildcard, other) in [
        (
            "C:\\work\\proj\\tmp\\*.log",
            "C:\\work\\proj\\out\\a\\*.txt",
        ),
        ("C:\\work\\proj\\tmp\\b*", "C:\\work\\proj\\out\\a\\*.txt"),
        ("C:\\work\\proj\\tmp\\*", "C:\\work\\proj\\src\\a\\*"),
    ] {
        let verdict = judge("C:\\work\\proj\\out", &[wildcard, other]);
        assert_eq!(
            verdict.decision(),
            Decision::Allowed,
            "{wildcard} and {other}: {:?}",
            verdict.findings()
        );
    }
}
