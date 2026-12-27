use super::*;

#[cfg(windows)]
#[test]
fn the_list_stops_at_its_ceiling_and_says_there_is_more() {
    check_list_ceiling("quarantine_enabled = false");
}

#[test]
fn the_quarantine_list_stops_at_its_ceiling_and_says_there_is_more() {
    check_list_ceiling("");
}

fn check_list_ceiling(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let mut actions = Vec::new();
    for name in ["act-first", "act-second", "act-third"] {
        let cache = bench.at(&bench.work.clone(), name);
        fs::create_dir_all(&cache).unwrap();
        for at in 0..20 {
            let file = bench.at(&cache, &format!("file-{at:02}.txt"));
            bench.file(&file);
        }
        let request = PlanRequest {
            operation: OperationRequest::DeleteRecursive,
            work_root: bench.work.clone(),
            targets: vec![TargetRequest {
                path: cache,
                repo_root: false,
            }],
            estimate: None,
        };
        actions.push(bench.ask(&gate, name, request, 0).0);
    }
    let log = bench.log.take().unwrap();
    let unbounded = desk_with(log, vec![gate], usize::MAX);
    let all = unbounded.pending(&session()).unwrap();
    assert_eq!(all.approvals.len(), 3);
    assert!(!all.more);
    let one = serde_json::to_vec(&all.approvals[0]).unwrap().len();
    let Desk { log, gates, .. } = unbounded.inner.into_inner().unwrap();

    // Room for a bit more than one action: the oldest is listed, with its effects.
    let max = one * 3 / 2 + 256;
    let desk = desk_with(log, gates, max);
    let page = desk.pending(&session()).unwrap();
    assert!(page.more);
    let [item] = &page.approvals[..] else {
        panic!("expected the oldest action only: {:?}", page.approvals);
    };
    assert_eq!(item["action_id"], actions[0].as_str());
    assert!(item["effects"].is_object());
    let reply = json!({"approvals": page.approvals, "more": page.more, "unreadable": u64::MAX});
    assert!(serde_json::to_vec(&reply).unwrap().len() <= max);
}

#[test]
fn the_list_never_takes_an_action_one_byte_past_its_ceiling() {
    let mut bench = Bench::new();
    let gate = bench.gate(OVER_LIMIT);
    for name in ["act-first", "act-second", "act-third"] {
        bench.waiting(&gate, name);
    }
    let log = bench.log.take().unwrap();
    let unbounded = desk_with(log, vec![gate], usize::MAX);
    let all = unbounded.pending(&session()).unwrap().approvals;
    assert_eq!(all.len(), 3);
    // The room of the envelope and, for each of the two oldest actions, its separator.
    let two = 128
        + all[..2]
            .iter()
            .map(|item| serde_json::to_vec(item).unwrap().len() + 1)
            .sum::<usize>();
    let Desk {
        mut log, mut gates, ..
    } = unbounded.inner.into_inner().unwrap();

    for (max, listed) in [(two, 2), (two - 1, 1)] {
        let desk = desk_with(log, gates, max);
        let page = desk.pending(&session()).unwrap();
        assert_eq!(page.approvals, all[..listed], "ceiling of {max} bytes");
        assert!(page.more);
        let reply = json!({"approvals": page.approvals, "more": page.more, "unreadable": u64::MAX});
        assert!(serde_json::to_vec(&reply).unwrap().len() <= max);
        Desk { log, gates, .. } = desk.inner.into_inner().unwrap();
    }
}

#[test]
fn requests_of_unserved_folders_never_fill_the_page() {
    let mut bench = Bench::with_storage("read_page_limit = 1");
    let other = bench.other_work();
    let unserved = bench.gate(OVER_LIMIT);
    let served = bench.gate_in(&other, OVER_LIMIT);
    bench.waiting(&unserved, "act-unserved");
    let (action, _, _) = bench.waiting(&served, "act-served");
    let desk = bench.desk(vec![served]);
    let pending = desk.pending(&session()).unwrap().approvals;
    let [item] = &pending[..] else {
        panic!("expected the served request: {pending:?}");
    };
    assert_eq!(item["action_id"], action.as_str());
}

#[test]
fn the_item_limit_reports_another_served_request() {
    let mut bench = Bench::with_storage("read_page_limit = 1");
    let gate = bench.gate(OVER_LIMIT);
    let other = bench.other_work();
    let unserved = bench.gate_in(&other, OVER_LIMIT);
    let (first, approval, hash) = bench.waiting(&gate, "act-first");
    bench.waiting(&unserved, "act-unserved");
    let (second, _, _) = bench.waiting(&gate, "act-second");
    bench.waiting(&unserved, "act-unserved-last");
    let desk = bench.desk(vec![gate]);
    let session = session();
    let page = desk.pending(&session).unwrap();
    assert_eq!(only(&page.approvals)["action_id"], first.as_str());
    assert!(page.more);

    let deny = params(&first, &approval, &hash, "deny");
    assert_eq!(desk.answer(&session, &deny, &new_id().unwrap()), Ok(false));
    let page = desk.pending(&session).unwrap();
    assert_eq!(only(&page.approvals)["action_id"], second.as_str());
    assert!(!page.more);
}

/// The records of effects this thread asked the log for while `run` ran.
fn records_read<R>(run: impl FnOnce() -> R) -> (R, usize) {
    let before = crate::gate::RECORDS_READ.with(std::cell::Cell::get);
    let result = run();
    let after = crate::gate::RECORDS_READ.with(std::cell::Cell::get);
    (result, after - before)
}

#[cfg(windows)]
#[test]
fn the_list_reads_records_up_to_its_ceiling_not_for_every_waiting_action() {
    check_list_reads_up_to_its_ceiling("quarantine_enabled = false");
}

#[test]
fn the_quarantine_list_reads_records_up_to_its_ceiling_not_for_every_waiting_action() {
    check_list_reads_up_to_its_ceiling("");
}

fn check_list_reads_up_to_its_ceiling(overrides: &str) {
    let mut reads = Vec::new();
    for waiting in [4, 8] {
        let mut bench = Bench::new();
        let gate = bench.gate(overrides);
        for at in 0..waiting {
            let name = format!("act-{at:02}");
            let folder = format!("cache-{at:02}");
            let path = bench.at(&bench.work, &folder);
            fs::create_dir_all(&path).unwrap();
            for file in 0..64 {
                bench.file(&bench.at(&path, &format!("entry-{file:02}")));
            }
            purge_in(&mut bench, &gate, &name, &folder);
        }
        let log = bench.log.take().unwrap();
        let unbounded = desk_with(log, vec![gate], usize::MAX);
        let all = unbounded.pending(&session()).unwrap();
        assert_eq!(all.approvals.len(), waiting);
        // The ids of the entries come from the file system and vary in length, so the
        // room is that of the two oldest actions as listed, not twice the first one.
        let two: usize = all.approvals[..2]
            .iter()
            .map(|item| serde_json::to_vec(item).unwrap().len() + 1)
            .sum();
        let Desk { log, gates, .. } = unbounded.inner.into_inner().unwrap();

        // Room for exactly two actions: the third record is never read.
        let desk = desk_with(log, gates, 128 + two);
        let (page, read) = records_read(|| desk.pending(&session()).unwrap());
        assert!(page.more);
        assert_eq!(page.approvals.len(), 2);
        reads.push(read);
    }
    assert_eq!(
        reads[0], reads[1],
        "records read grow with the waiting actions"
    );
    assert_eq!(reads[0], 2);
}

#[cfg(windows)]
#[test]
fn effects_at_half_the_ceiling_are_listed() {
    check_effects_at_half_the_ceiling("quarantine_enabled = false");
}

#[test]
fn quarantine_effects_at_half_the_ceiling_are_listed() {
    check_effects_at_half_the_ceiling("");
}

fn check_effects_at_half_the_ceiling(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    purge(&mut bench, &gate, "act-half");
    let all = desk_with(bench.log.take().unwrap(), vec![gate], usize::MAX);
    let page = all.pending(&session()).unwrap();
    let effects = &only(&page.approvals)["effects"];
    assert!(effects.is_object());
    let ceiling = 2 * serde_json::to_vec(effects).unwrap().len();
    let Desk { log, gates, .. } = all.inner.into_inner().unwrap();
    let desk = desk_with(log, gates, ceiling);
    let page = desk.pending(&session()).unwrap();
    assert_eq!(&only(&page.approvals)["effects"], effects);
}

#[cfg(windows)]
#[test]
fn a_record_larger_than_half_the_list_is_never_read() {
    check_record_larger_than_half_the_list("quarantine_enabled = false");
}

#[test]
fn a_quarantine_record_larger_than_half_the_list_is_never_read() {
    check_record_larger_than_half_the_list("");
}

fn check_record_larger_than_half_the_list(overrides: &str) {
    let mut bench = Bench::new();
    let gate = bench.gate(overrides);
    let (action, approval, hash, _) = purge(&mut bench, &gate, "act-wide");
    let desk = desk_with(bench.log.take().unwrap(), vec![gate], 64);
    let session = session();
    let (pending, read) = records_read(|| desk.pending(&session).unwrap());
    assert_eq!(read, 0);
    assert!(
        only(&pending.approvals)["not_approvable"]
            .as_array()
            .unwrap()
            .contains(&json!("effects_not_listed"))
    );
    let approve = params(&action, &approval, &hash, "approve");
    let (answer, read) = records_read(|| desk.answer(&session, &approve, &new_id().unwrap()));
    assert_eq!(answer, Err(ApiError::ApprovalNotApprovable));
    assert_eq!(read, 0);
}
