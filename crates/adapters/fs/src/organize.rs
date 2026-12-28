//! The organize plan of `ads-core`, on disk, inside the one folder it names.
//!
//! A dry run — and a plan with no consented item — touches nothing. A run first lists the
//! folder again by open handles and requires that this listing of now plans, with the same
//! policy, to exactly the record that was consented; a folder that changed since the dry run
//! is refused with the disk intact. Then each consented item is copied to its backup place
//! before it is moved, one item at a time, and checked again after its move: nothing is ever
//! removed or replaced, no link is followed, moved or entered, and nothing leaves the chosen
//! folder. A failure in the middle stops there and says what moved and what did not; every
//! item is either where it was or where the plan said, and the backups of the items that
//! moved are on disk.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io::Read;
use std::path::Path;

use ads_contracts::{RecordOrganizePlanV1, RecordOrganizePlanV1MovesItem as Move};
use ads_core::organize::{self as planner, Entry, EntryKind, OrganizePolicy};

use crate::disk::{Disk, Probe};
use crate::fence::{Fence, FenceBinding, FenceError, Kind, check_name};
use crate::limits::Limits;
use crate::reason::{Reason, Stop};
use crate::survey::{Seen, list, list_past, open_listed};

/// One consented item that is at its destination: backed up before the move and checked
/// after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedItem {
    /// The name the item had in the chosen folder.
    pub source: String,
    /// Where it is now, as the plan writes it.
    pub destination: String,
    /// Where its backup copy is, as the plan writes it.
    pub backup: String,
}

/// What an apply made of a plan.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The consented items that moved, each one backed up and checked, in the order of the
    /// plan.
    pub moved: Vec<MovedItem>,
    /// The item the run stopped at, when it stopped in the middle. Where it is depends on
    /// the reason: a copy or a move refused before its system call left it where it was;
    /// `E_FS_MOVE_UNVERIFIED` means it left and where it arrived is not promised.
    pub failed: Option<String>,
    /// The consented items after the failed one: not touched.
    pub not_attempted: Vec<String>,
}

/// An apply that stopped: why, and what it had made until then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyFailure {
    pub stop: Stop,
    /// What moved and what did not; empty when nothing was touched.
    pub outcome: Outcome,
}

impl fmt::Display for ApplyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.stop)?;
        if self.outcome.failed.is_some() {
            write!(
                f,
                "; {} moved, {} not attempted",
                self.outcome.moved.len(),
                self.outcome.not_attempted.len()
            )?;
        }
        Ok(())
    }
}

impl Error for ApplyFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.stop)
    }
}

/// Applies organize plans inside one chosen folder, opened as a fence at construction.
pub struct Organizer {
    fence: FenceBinding,
    limits: Limits,
    probe: Option<Box<dyn Probe + Send>>,
}

impl Organizer {
    /// Opens the chosen folder as a fence: resolved once, then walked name by name from the
    /// root of the volume without following a link, exactly as the executor's fence.
    pub fn new(root: &Path) -> Result<Self, FenceError> {
        Ok(Self {
            fence: FenceBinding::build(root, false, || {}, &mut |_| {})?,
            limits: Limits::defaults(),
            probe: None,
        })
    }

    /// The chosen folder as a plan writes it.
    pub fn fence_text(&self) -> String {
        self.fence.text()
    }

    /// The top-level entries of the chosen folder, listed by open handles exactly as an apply
    /// lists them, no link followed: at most `ceiling` + 1, so a planner refuses a folder over
    /// its ceiling without the rest being read. Touches nothing.
    pub fn list(&self, ceiling: usize) -> Result<Vec<Entry>, Stop> {
        let fence = self.fence.open()?;
        Ok(listing(&fence, Some(ceiling))?.0)
    }

    /// Has `probe` told about every mutation this apply makes, as the executor's probe.
    pub fn with_probe(mut self, probe: Box<dyn Probe + Send>) -> Self {
        self.probe = Some(probe);
        self
    }

    /// The content of the file `name` of the chosen folder, at most `max_bytes`. Only a
    /// regular file with one name is read: no link is followed.
    pub fn read(&self, name: &str, max_bytes: usize) -> Result<Vec<u8>, Stop> {
        check_name(name)?;
        let fence = self.fence.open()?;
        let rel = [name.to_owned()];
        let (spot, entry) = fence.existing(&rel)?;
        let refuse =
            |reason, what: &str| Err(Stop::new(reason, format!("{} {what}", fence.text_of(&rel))));
        if entry.kind != Kind::File {
            return refuse(Reason::Unsupported, "is not a regular file");
        }
        let (file, meta) = spot
            .parent
            .open_file(&spot.name, false)
            .map_err(|error| Stop::io("opening", fence.text_of(&rel), error))?;
        if meta.kind != Some(Kind::File) || meta.id != entry.meta.id {
            return refuse(Reason::Changed, "changed while it was opened");
        }
        if meta.links != 1 {
            return refuse(Reason::Unsupported, "has more than one name");
        }
        let mut bytes = Vec::new();
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| Stop::io("reading", fence.text_of(&rel), error))?;
        if bytes.len() > max_bytes {
            return refuse(Reason::Unsupported, "is larger than what is read");
        }
        Ok(bytes)
    }

    /// Writes `bytes` as the new file `name` of the chosen folder, and then as its copy
    /// `backup`. Neither may exist: nothing is overwritten, and a name already taken is
    /// refused before the first write.
    pub fn publish(&mut self, name: &str, backup: &str, bytes: &[u8]) -> Result<(), Stop> {
        let fence = self.fence.open()?;
        let files = [vec![name.to_owned()], vec![backup.to_owned()]];
        for rel in &files {
            check_name(&rel[0])?;
            if fence.locate(rel)?.entry.is_some() {
                return Err(Stop::new(Reason::DestinationTaken, fence.text_of(rel)));
            }
        }
        let mut disk = Disk {
            fence: &fence,
            floor: &[],
            private: None,
            work: 0,
            probe: self
                .probe
                .as_deref_mut()
                .map(|probe| probe as &mut (dyn Probe + 'static)),
            limits: &self.limits,
            laid: Vec::new(),
            holding: None,
        };
        files.iter().try_for_each(|rel| disk.write_new(rel, bytes))
    }

    /// Runs `plan` in the chosen folder. `policy` is the trusted one the plan is judged
    /// with again, and `plan_fence` is the gate and the CLI profiles of [`planner`]: the
    /// record only runs where the planner would still make it.
    ///
    /// A dry run, and a plan with no consented item, return an empty outcome without any
    /// disk access. A refusal before the first change carries an empty outcome; a failure
    /// in the middle carries what moved and what did not.
    pub fn apply(
        &mut self,
        plan: &RecordOrganizePlanV1,
        policy: &OrganizePolicy,
        plan_fence: &planner::Fence<'_>,
    ) -> Result<Outcome, Box<ApplyFailure>> {
        // Pure: the record has to be one the trusted policy executes, and only the items
        // consented out of the dry run may run. Nothing here has looked at the disk.
        let moves = planner::executable(plan, policy, plan_fence)
            .map_err(|error| refused(Stop::new(Reason::PolicyDenies, error)))?;
        if moves.is_empty() {
            return Ok(Outcome::default());
        }

        let fence = self.fence.open().map_err(refused)?;
        if fence.text() != plan.root.as_str() {
            return Err(refused(Stop::new(
                Reason::Changed,
                format!(
                    "the folder that is open is {} and the plan names {}",
                    fence.text(),
                    plan.root
                ),
            )));
        }

        // The listing of now, by open handles: what the plan is compared with, and the
        // inventory every move is bound to.
        let (entries, inventory) = listing(&fence, None).map_err(refused)?;

        // The folder of now has to plan to exactly this record, with the same policy: the
        // same moves, whatever their consent, and the same skipped items. Anything else is
        // a folder that changed since the dry run, and nothing is touched.
        let fresh = planner::plan(
            policy,
            plan_fence,
            plan.root.as_str(),
            plan.plan_id.clone(),
            plan.created_at.clone(),
            &entries,
        )
        .map_err(|error| {
            refused(Stop::new(
                Reason::Changed,
                format!("the folder of now makes no such plan: {error}"),
            ))
        })?;
        if !same_plan(&fresh, plan) {
            return Err(refused(Stop::new(
                Reason::Changed,
                "the folder is not the one this plan was made from",
            )));
        }

        // Before the first change: the backup folder of this plan and the destination of
        // every consented item have to be vacant, with nothing but plain folders on the way.
        let batch = batch_of(moves[0].backup.as_str());
        preflight(&fence, &batch, &moves).map_err(refused)?;

        let mut disk = Disk {
            fence: &fence,
            floor: &[],
            private: None,
            work: 0,
            probe: self
                .probe
                .as_deref_mut()
                .map(|probe| probe as &mut (dyn Probe + 'static)),
            limits: &self.limits,
            laid: Vec::new(),
            holding: None,
        };

        // The backup folder of this plan, made exclusively before the first copy: two runs
        // of one plan never share a backup place, and the second one is refused.
        disk.ensure_dir(&batch[..1])
            .and_then(|_| disk.create_dir(&batch, false))
            .map_err(|stop| {
                Box::new(ApplyFailure {
                    stop,
                    outcome: Outcome::default(),
                })
            })?;

        let mut outcome = Outcome::default();
        for (index, item) in moves.iter().enumerate() {
            let source = [item.source.as_str().to_owned()];
            let destination = segments(item.destination.as_str());
            let backup = segments(item.backup.as_str());
            let Some(seen) = inventory.get(item.source.as_str()) else {
                // Unreachable: the fresh plan made this very move out of this inventory.
                let stop = Stop::new(
                    Reason::Changed,
                    format!("{} is not in the listing", item.source),
                );
                return Err(stopped(stop, outcome, index, &moves));
            };
            let result = disk
                .copy_new(&source, seen, &backup)
                .and_then(|()| disk.ensure_dir(&destination[..1]))
                .and_then(|_| disk.rename(&source, seen, &destination, Reason::DestinationTaken))
                .and_then(|()| checked(&fence, seen, &destination, &backup));
            match result {
                Ok(()) => outcome.moved.push(MovedItem {
                    source: item.source.as_str().to_owned(),
                    destination: item.destination.as_str().to_owned(),
                    backup: item.backup.as_str().to_owned(),
                }),
                Err(stop) => return Err(stopped(stop, outcome, index, &moves)),
            }
        }
        Ok(outcome)
    }
}

fn refused(stop: Stop) -> Box<ApplyFailure> {
    Box::new(ApplyFailure {
        stop,
        outcome: Outcome::default(),
    })
}

/// A failure at the item `index`: it failed, and the ones after it were not attempted.
fn stopped(stop: Stop, mut outcome: Outcome, index: usize, moves: &[&Move]) -> Box<ApplyFailure> {
    outcome.failed = Some(moves[index].source.as_str().to_owned());
    outcome.not_attempted = moves[index + 1..]
        .iter()
        .map(|item| item.source.as_str().to_owned())
        .collect();
    Box::new(ApplyFailure { stop, outcome })
}

/// The top-level entries of the open fence, as the planner lists them, and the inventory
/// of the objects under their names. An entry the fence does not admit — a special file,
/// another volume, another mount — refuses the listing, and with it the apply. With a
/// `ceiling`, at most that many entries plus one are read.
fn listing(
    fence: &Fence<'_>,
    ceiling: Option<usize>,
) -> Result<(Vec<Entry>, BTreeMap<String, Seen>), Stop> {
    let root = fence.open_dir(&[])?;
    let names = match ceiling {
        Some(ceiling) => list_past(fence, &root, &[], ceiling)?,
        None => list(fence, &root, &[])?,
    };
    let mut entries = Vec::new();
    let mut inventory = BTreeMap::new();
    for name in names {
        let rel = [name.clone()];
        let entry = open_listed(fence, &root, &rel, &name)?;
        entries.push(Entry {
            kind: match entry.kind {
                Kind::Dir => EntryKind::Directory,
                Kind::File => EntryKind::File,
                Kind::Link => EntryKind::Symlink,
            },
            name: name.clone(),
        });
        inventory.insert(
            name,
            Seen {
                id: entry.meta.id,
                kind: entry.kind,
                size: match entry.kind {
                    Kind::File => entry.meta.size,
                    Kind::Dir | Kind::Link => 0,
                },
                children: BTreeMap::new(),
            },
        );
    }
    Ok((entries, inventory))
}

/// Whether `fresh` plans the same moves as the record that was consented — whatever their
/// consent — and the same skipped items.
fn same_plan(fresh: &RecordOrganizePlanV1, consented: &RecordOrganizePlanV1) -> bool {
    fresh.skipped == consented.skipped
        && fresh.moves.as_slice().len() == consented.moves.as_slice().len()
        && fresh
            .moves
            .as_slice()
            .iter()
            .zip(consented.moves.as_slice())
            .all(|(made, wanted)| {
                made.source == wanted.source
                    && made.destination == wanted.destination
                    && made.backup == wanted.backup
                    && made.category == wanted.category
            })
}

/// The names of a path of the record (`a/b` becomes `["a", "b"]`).
fn segments(relative: &str) -> Vec<String> {
    relative.split('/').map(str::to_owned).collect()
}

/// The backup folder of one plan: every backup place of the record starts with it.
fn batch_of(backup: &str) -> Vec<String> {
    let mut batch = segments(backup);
    batch.pop();
    batch
}

/// Everything the run is about to make or take has to be vacant now, while nothing has
/// been touched: the folder of the plan's backups and the destination of every consented
/// item.
fn preflight(fence: &Fence<'_>, batch: &[String], moves: &[&Move]) -> Result<(), Stop> {
    vacant(fence, batch)?;
    for item in moves {
        vacant(fence, &segments(item.destination.as_str()))?;
    }
    Ok(())
}

/// The place `rel` has to be vacant, and every folder on the way to it has to be a plain
/// folder or absent: a file is `NotADirectory`, a link is `LinkInPath`.
fn vacant(fence: &Fence<'_>, rel: &[String]) -> Result<(), Stop> {
    for depth in 1..rel.len() {
        match fence.locate(&rel[..depth])?.entry.map(|entry| entry.kind) {
            // Nothing on the way exists, so the place itself does not either.
            None => return Ok(()),
            Some(Kind::Dir) => {}
            Some(Kind::File) => {
                return Err(Stop::new(
                    Reason::NotADirectory,
                    format!("{} is not a folder", fence.text_of(&rel[..depth])),
                ));
            }
            Some(Kind::Link) => {
                return Err(Stop::new(
                    Reason::LinkInPath,
                    format!("{} is a link", fence.text_of(&rel[..depth])),
                ));
            }
        }
    }
    if fence.locate(rel)?.entry.is_some() {
        return Err(Stop::new(
            Reason::DestinationTaken,
            format!("{} exists", fence.text_of(rel)),
        ));
    }
    Ok(())
}

/// The check after the move: the destination holds the very object that was consented, and
/// the backup place holds a regular file of the same size, confirmed on disk.
fn checked(
    fence: &Fence<'_>,
    seen: &Seen,
    destination: &[String],
    backup: &[String],
) -> Result<(), Stop> {
    let (_, entry) = fence.existing(destination)?;
    if entry.kind != Kind::File || entry.meta.id != seen.id {
        return Err(Stop::new(
            Reason::MoveUnverified,
            format!(
                "{} is not the file that was moved there",
                fence.text_of(destination)
            ),
        ));
    }
    let (_, copy) = fence.existing(backup)?;
    if copy.kind != Kind::File || copy.meta.size != seen.size {
        return Err(Stop::new(
            Reason::Unconfirmed,
            format!(
                "the backup at {} is not the copy that was confirmed",
                fence.text_of(backup)
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_path_is_split_into_plain_names() {
        assert_eq!(segments("images/a.jpg"), ["images", "a.jpg"]);
        assert_eq!(segments("a.jpg"), ["a.jpg"]);
        assert_eq!(batch_of(".ads-backup/01JD/a.jpg"), [".ads-backup", "01JD"]);
    }
}
