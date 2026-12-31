//! What the operations need of each drive, which the drive cards show.

use super::Meter;
use super::page::name;
use crate::core::drives::{Device, Flow, Need, Use};
use crate::core::unlock::Words;
use gozler_fileops::{Access, Disk, Hold, Operation, OperationId};
use std::collections::HashMap;

/// Every device of every operation of `listed`, a device once for each
/// operation.
pub(super) fn uses<'a>(
    words: &Words,
    listed: impl IntoIterator<Item = &'a Operation>,
    meters: &HashMap<OperationId, Meter>,
) -> Vec<Use> {
    let mut uses: Vec<Use> = Vec::new();
    for operation in listed {
        let first = uses.len();
        for used in &operation.devices {
            let shown = used.name.to_string_lossy();
            let Some(device) = device(&used.disk, &shown) else {
                continue;
            };
            let need = match used.hold {
                Hold::Held | Hold::Beside => Need::Used {
                    flow: flow(used.access),
                    copied: None,
                },
                Hold::Silent => Need::Silent,
                Hold::Awaited => Need::Awaited,
            };
            // Two partitions of one disk, or two shares of one server.
            if let Some(known) = uses[first..].iter_mut().find(|one| one.device == device) {
                known.need = known.need.join(need);
                known.letters.extend(letter(&shown));
            } else {
                uses.push(Use {
                    device,
                    in_queue: used.disk.clone(),
                    letters: letter(&shown).into_iter().collect(),
                    need,
                    operation: name(words, &operation.request),
                });
            }
        }
        let id = super::retries::id(operation);
        let speed = meters.get(&id).and_then(Meter::speed);
        for one in &mut uses[first..] {
            if let Need::Used {
                flow: Some(_),
                copied,
            } = &mut one.need
            {
                *copied = speed.map(|speed| speed.bytes);
            }
        }
    }
    uses
}

fn device(disk: &Disk, name: &str) -> Option<Device> {
    match disk {
        Disk::Number(number) => Some(Device::Disk(*number)),
        // The engine's own name of the server is in upper case.
        Disk::Server(_) => Device::server(name),
        Disk::Volume(_) => Some(Device::Volume(name.to_owned())),
    }
}

fn flow(access: Access) -> Option<Flow> {
    match access {
        Access::Read => Some(Flow::Read),
        Access::Write => Some(Flow::Write),
        Access::Both => Some(Flow::Both),
        Access::None => None,
    }
}

/// The drive letter of a location that is named "E:".
fn letter(name: &str) -> Option<char> {
    let mut start = name.strip_prefix(r"\\?\").unwrap_or(name).chars();
    let letter = start.next().filter(char::is_ascii_alphabetic)?;
    (start.next() == Some(':')).then(|| letter.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::tests::{English, english};
    use gozler_fileops::{
        Destination, Policy, Request, Running, RunningPhase, SourcesFolder, State,
    };
    use std::path::PathBuf;
    use std::sync::Arc;

    fn on(name: &str, access: Access, hold: Hold) -> gozler_fileops::Device {
        gozler_fileops::Device {
            disk: Disk::Number(0),
            name: PathBuf::from(name),
            access,
            hold,
            blocks: false,
        }
    }

    fn running(devices: Vec<gozler_fileops::Device>) -> Operation {
        Operation {
            id: OperationId::for_tests(1),
            folder: SourcesFolder::Shared(r"C:\".to_owned()),
            request: Arc::new(Request::Copy {
                policy: Policy::default(),
                sources: vec![PathBuf::from(r"C:\Music")],
                destination: Destination::Folder(PathBuf::from(r"D:\Backup")),
                left_out: Vec::new(),
            }),
            state: State::Running(Running {
                phase: RunningPhase::Executing,
                items: 0,
                bytes: 0,
                passed: 0,
                failures: Default::default(),
                total: None,
                renames: false,
                paused: false,
                yielded: false,
                waiting_for: None,
                current: None,
                calls: 0,
            }),
            restored: false,
            asks: false,
            editable: false,
            can_continue: false,
            removed: false,
            devices,
            retries: Vec::new(),
        }
    }

    /// The card would show only one of the two directions, and a drive at work
    /// whose only copy is paused.
    #[test]
    fn a_copy_between_two_partitions_uses_one_disk_both_ways_until_it_is_paused() {
        let strings = english();
        let words = Words {
            strings: &strings,
            numbers: &English,
            windows: &|_| String::new(),
        };
        let need = |hold| {
            let operation = running(vec![
                on("D:", Access::Write, hold),
                on("C:", Access::Read, hold),
            ]);
            let uses = uses(&words, &[operation], &HashMap::new());
            assert_eq!(uses.len(), 1);
            assert_eq!(uses[0].device, Device::Disk(0));
            uses[0].need
        };
        let both = Need::Used {
            flow: Some(Flow::Both),
            copied: None,
        };
        assert_eq!(need(Hold::Held), both);
        assert_eq!(need(Hold::Awaited), Need::Awaited);
    }
}
