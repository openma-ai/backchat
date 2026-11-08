//! Editing groups measured from the original controlled Chromium text input.
//! A pause does not split typing. Clipboard edits, changed selections and blur do.
use super::Snapshot;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditKind { Insert, Backward, Forward, Atomic, Composition }
struct Edit {
    before: Snapshot,
    after: Snapshot,
    last_kind: EditKind,
    opened_backward: bool,
}
#[derive(Default)]
pub(super) struct EditHistory {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    open: bool,
}
impl EditHistory {
    pub fn clear(&mut self) { *self=Self::default(); }
    pub fn close(&mut self) { self.open=false; }
    pub fn record(&mut self, before:Snapshot, after:Snapshot, kind:EditKind, replaced:Range<usize>) {
        if before.text==after.text && before.selection==after.selection {return;}
        let merge=self.open && kind!=EditKind::Atomic && self.undo.last().is_some_and(|edit| {
            edit.after.text==before.text && (kind==EditKind::Composition || edit.after.selection==before.selection) &&
                match kind { EditKind::Backward=>edit.last_kind==EditKind::Backward, EditKind::Composition=>edit.last_kind==EditKind::Composition, _=>edit.last_kind!=EditKind::Atomic && edit.last_kind!=EditKind::Composition }
        });
        self.redo.clear();
        if merge {
            let edit=self.undo.last_mut().unwrap();
            if kind==EditKind::Backward && edit.opened_backward {
                edit.before.selection.start=replaced.start;
                edit.before.reversed=false;
            } else if kind==EditKind::Forward {
                // The controlled source restores just the final forward range,
                // except a backward-opened group extends its original deletion.
                if edit.opened_backward {edit.before.selection.end+=replaced.len();}
                else {edit.before.selection=replaced.clone();}
                edit.before.reversed=false;
            }
            edit.after=after;
            edit.last_kind=kind;
        } else {
            let mut before=before;
            if matches!(kind,EditKind::Backward|EditKind::Forward) && before.selection.is_empty() {
                before.selection=replaced;
                before.reversed=false;
            }
            if self.undo.len()==1000 {self.undo.remove(0);}
            self.undo.push(Edit {before,after,last_kind:kind,opened_backward:kind==EditKind::Backward});
        }
        self.open=kind!=EditKind::Atomic;
    }
    pub fn undo(&mut self)->Option<Snapshot> {
        self.close();let edit=self.undo.pop()?;let snapshot=edit.before.clone();self.redo.push(edit);Some(snapshot)
    }
    pub fn redo(&mut self)->Option<Snapshot> {
        self.close();let edit=self.redo.pop()?;let snapshot=edit.after.clone();self.undo.push(edit);Some(snapshot)
    }
}
