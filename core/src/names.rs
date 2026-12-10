use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirEntryExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use memchr::memmem;

use crate::files;
use crate::probe::Drift;
use crate::protected::{self, loosely, same_place};

const NONE: u32 = u32::MAX;
const MAGIC: &[u8; 8] = b"RAIDENNM";
const VERSION: u32 = 7;
const SEPARATOR: u8 = b'/';
const NEVER_INDEX: &str = ".metadata_never_index";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Root,
    Folder,
    File,
    Other,
}

impl Kind {
    fn code(self) -> u8 {
        match self {
            Self::Root => 0,
            Self::Folder => 1,
            Self::File => 2,
            Self::Other => 3,
        }
    }

    fn from_code(code: u8) -> io::Result<Self> {
        match code {
            0 => Ok(Self::Root),
            1 => Ok(Self::Folder),
            2 => Ok(Self::File),
            _ => Ok(Self::Other),
        }
    }
}

const KIND_BITS: u8 = 0b11;
const ALIVE: u8 = 0b100;
const BLOCKED: u8 = 0b1000;
const FOREIGN: u8 = 0b1_0000;
const WITHHELD: u8 = 0b10_0000;
const KEPT_FLAGS: u8 = KIND_BITS | BLOCKED | FOREIGN | WITHHELD;

#[derive(Debug, Default)]
pub struct Names {
    home: String,
    parent: Vec<u32>,
    first_child: Vec<u32>,
    next_sibling: Vec<u32>,
    flags: Vec<u8>,
    name_at: Vec<u32>,
    folded_at: Vec<u32>,
    inode: Vec<u64>,
    folders: Vec<u32>,
    changed_at: Vec<u64>,
    device: u64,
    names: Vec<u8>,
    folded: Vec<u8>,
    dead: usize,
    withheld: Vec<PathBuf>,
    blocked: BTreeSet<u32>,
    blocked_paths: OnceLock<Arc<[String]>>,
    generation: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stamp {
    pub home: u64,
    pub drive: u64,
    pub history: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub shape: files::Shape,
    pub closeness: u8,
}

#[derive(Debug, Default)]
pub struct Changes(Vec<Compared>, u64, Vec<(PathBuf, bool)>);

#[derive(Debug, Default)]
pub struct Plan {
    generation: u64,
    waiting: Vec<Compared>,
    edit: Option<Edit>,
    changed: bool,
}

#[derive(Debug)]
struct Edit {
    folder: u32,
    changed_at: u64,
    readable: bool,
    foreign: bool,
    local: bool,
    begun: bool,
    kept: Vec<u32>,
    doomed: Vec<u32>,
    grafts: Vec<Graft>,
    grafted: usize,
    first: u32,
}

#[derive(Debug, Clone, Copy)]
enum Parent {
    Known(u32),
    Grafted(usize),
}

#[derive(Debug)]
struct Graft {
    parent: Parent,
    kind: Kind,
    inode: u64,
    name: String,
    folded: String,
    flags: u8,
    changed_at: u64,
}

#[derive(PartialEq, Eq, Hash)]
struct Key<'a> {
    name: &'a str,
    kind: Kind,
    inode: u64,
    foreign: bool,
}

impl<'a> Key<'a> {
    fn of(listed: &'a Listed) -> Self {
        Self {
            name: &listed.name,
            kind: listed.kind,
            inode: listed.inode,
            foreign: listed.foreign,
        }
    }
}

pub trait Look {
    fn look<T>(&self, at: impl FnOnce(&Names) -> T) -> Option<T>;

    fn listing(&self, _folder: &Path) {}
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn also_read(&self) -> &[(PathBuf, bool)] {
        &self.2
    }
}

impl Look for Names {
    fn look<T>(&self, at: impl FnOnce(&Names) -> T) -> Option<T> {
        Some(at(self))
    }
}

struct Facts {
    path: String,
    alive: bool,
    withheld: bool,
    foreign: bool,
    opens: bool,
    blocked: bool,
    root: bool,
    listed_at: u64,
}

struct OnDisk {
    folder: bool,
    foreign: bool,
    changed_at: u64,
    changed_itself: bool,
}

impl Facts {
    fn on_disk(&self, device: u64) -> OnDisk {
        let found = std::fs::symlink_metadata(&self.path).ok();
        let folder = found.as_ref().is_some_and(std::fs::Metadata::is_dir);
        OnDisk {
            folder,
            foreign: !self.root && found.as_ref().is_some_and(|found| found.dev() != device),
            changed_at: found.as_ref().filter(|_| folder).map_or(0, stamp),
            changed_itself: found.as_ref().is_some_and(changed_itself),
        }
    }
}

impl OnDisk {
    fn changed_since(&self, listed_at: u64) -> bool {
        listed_at == 0 || self.changed_at != listed_at
    }
}

struct Start {
    generation: u64,
    device: u64,
    withheld: Vec<PathBuf>,
    chain: Vec<(u32, String)>,
}

struct Reader<'a, V> {
    view: &'a V,
    device: u64,
    withheld: &'a [PathBuf],
}

#[derive(Debug)]
struct Compared {
    folder: u32,
    changed_at: u64,
    on_disk: Option<Vec<Tree>>,
    anew: bool,
    foreign: bool,
    local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Listed {
    name: String,
    kind: Kind,
    inode: u64,
    foreign: bool,
}

#[derive(Debug)]
struct Tree {
    listed: Listed,
    changed_at: u64,
    inside: Option<Vec<Tree>>,
    withheld: bool,
}

pub use crate::files::fold;

fn broken(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn offset(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(NONE)
}

type Scored = (u8, usize, u32);

struct Wanted<'a> {
    words: &'a [memmem::Finder<'static>],
    query: &'a str,
    left_out: &'a [u32],
}

struct Above {
    folder: u32,
    depth: usize,
    holds: Vec<bool>,
    left_out: bool,
}

impl Default for Above {
    fn default() -> Self {
        Self {
            folder: NONE,
            depth: 0,
            holds: Vec::new(),
            left_out: false,
        }
    }
}

fn named_by(
    name: &[u8],
    scanned: usize,
    words: &[memmem::Finder],
    held_above: &[bool],
) -> Option<bool> {
    let mut all_in_name = true;
    for (at, (word, held)) in words.iter().zip(held_above).enumerate() {
        let here = at == scanned || word.find(name).is_some();
        if !here && !held {
            return None;
        }
        all_in_name &= here;
    }
    Some(all_in_name)
}

struct Best {
    most: usize,
    kept: Vec<Scored>,
    worst: Option<Scored>,
}

impl Best {
    fn would_keep(&self, scored: &Scored) -> bool {
        self.worst
            .is_none_or(|worst| best_first(scored, &worst).is_lt())
    }

    fn keep(&mut self, scored: Scored) {
        self.kept.push(scored);
        if self.most > 0 && self.kept.len() >= self.most.saturating_mul(2) {
            self.trim();
            self.worst = self.kept.last().copied();
        }
    }

    fn trim(&mut self) {
        if self.most > 0 && self.kept.len() > self.most {
            self.kept.select_nth_unstable_by(self.most - 1, best_first);
            self.kept.truncate(self.most);
        }
    }
}

fn best_first(a: &Scored, b: &Scored) -> std::cmp::Ordering {
    b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
}

impl Names {
    pub fn new(home: &str) -> Self {
        let home = home.trim_end_matches('/').to_owned();
        let mut names = Self {
            device: device_of(&home),
            home: home.clone(),
            ..Self::default()
        };
        names.push(NONE, Kind::Root, &home, 0);
        names.push(0, Kind::Root, &Self::drive_name(&home), 0);
        names
    }

    pub fn build(home: &str) -> Self {
        Self::build_withholding(home, &[])
    }

    pub fn build_withholding(home: &str, withheld: &[PathBuf]) -> Self {
        let mut names = Self::new(home);
        names.withheld = withheld.to_vec();
        names.scan(0);
        names.scan(1);
        names.shrink();
        names
    }

    pub fn withheld(&self) -> &[PathBuf] {
        &self.withheld
    }

    pub fn withhold(&mut self, path: &Path) {
        if !self.holds_back(path) {
            self.withheld.push(path.to_owned());
        }
        let id = self.exactly(path);
        if id == NONE {
            return;
        }
        self.mark(id, WITHHELD | BLOCKED);
        let (kept, gone): (Vec<u32>, Vec<u32>) = self
            .children(id)
            .partition(|child| self.kind(*child) == Kind::Root);
        for child in gone {
            self.kill_below(child);
        }
        self.first_child[id as usize] = NONE;
        for child in kept.into_iter().rev() {
            self.next_sibling[child as usize] = self.first_child[id as usize];
            self.first_child[id as usize] = child;
        }
        self.note_changed(id, 0);
    }

    pub fn allow(&mut self, path: &Path) {
        self.withheld.retain(|kept| !same_place(kept, path));
        let id = self.exactly(path);
        if id != NONE {
            self.flags[id as usize] &= !WITHHELD;
        }
    }

    fn exactly(&self, path: &Path) -> u32 {
        let id = self.locate(path);
        if id != NONE && same_place(Path::new(&self.path(id)), path) {
            id
        } else {
            NONE
        }
    }

    fn withheld_at(&self, id: u32) -> bool {
        self.flags[id as usize] & WITHHELD != 0
    }

    fn holds_back(&self, path: &Path) -> bool {
        withholds(&self.withheld, path)
    }

    pub fn withheld_as_listed(&self) -> Vec<PathBuf> {
        self.withheld
            .iter()
            .map(|path| match self.exactly(path) {
                NONE => path.clone(),
                id => PathBuf::from(self.path(id)),
            })
            .collect()
    }

    fn drive_name(home: &str) -> String {
        files::icloud_drive(home)[home.len() + 1..].to_owned()
    }

    pub fn len(&self) -> usize {
        self.parent.len() - self.dead
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 2
    }

    pub fn home(&self) -> &str {
        &self.home
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn bytes(&self) -> usize {
        let words = self.parent.capacity()
            + self.first_child.capacity()
            + self.next_sibling.capacity()
            + self.name_at.capacity()
            + self.folded_at.capacity();
        (words + self.folders.capacity()) * size_of::<u32>()
            + (self.inode.capacity() + self.changed_at.capacity()) * size_of::<u64>()
            + self.flags.capacity()
            + self.names.capacity()
            + self.folded.capacity()
    }

    fn shrink(&mut self) {
        fn fit<T>(list: &mut Vec<T>) {
            list.shrink_to_fit();
            list.reserve_exact(list.len() / 32);
        }
        fit(&mut self.parent);
        fit(&mut self.first_child);
        fit(&mut self.next_sibling);
        fit(&mut self.flags);
        fit(&mut self.name_at);
        fit(&mut self.folded_at);
        fit(&mut self.inode);
        fit(&mut self.folders);
        fit(&mut self.changed_at);
        fit(&mut self.names);
        fit(&mut self.folded);
    }

    fn push(&mut self, parent: u32, kind: Kind, name: &str, inode: u64) -> u32 {
        let folded = if kind == Kind::Root {
            String::new()
        } else {
            fold(name)
        };
        self.push_folded(parent, kind, name, &folded, inode)
    }

    fn push_folded(
        &mut self,
        parent: u32,
        kind: Kind,
        name: &str,
        folded: &str,
        inode: u64,
    ) -> u32 {
        let id = offset(self.parent.len());
        self.parent.push(parent);
        self.inode.push(inode);
        self.first_child.push(NONE);
        self.flags.push(kind.code() | ALIVE);
        self.name_at.push(offset(self.names.len()));
        self.folded_at.push(offset(self.folded.len()));
        self.names.extend_from_slice(name.as_bytes());
        self.folded.extend_from_slice(folded.as_bytes());
        self.folded.push(SEPARATOR);
        if matches!(kind, Kind::Root | Kind::Folder) {
            self.folders.push(id);
            self.changed_at.push(0);
        }
        if parent == NONE {
            self.next_sibling.push(NONE);
        } else {
            self.next_sibling.push(self.first_child[parent as usize]);
            self.first_child[parent as usize] = id;
        }
        id
    }

    fn changed_when_listed(&self, folder: u32) -> u64 {
        self.folders
            .binary_search(&folder)
            .map_or(0, |at| self.changed_at[at])
    }

    fn note_changed(&mut self, folder: u32, changed_at: u64) {
        if let Ok(at) = self.folders.binary_search(&folder) {
            self.changed_at[at] = changed_at;
        }
    }

    fn shape(&self, id: u32) -> files::Shape {
        match self.kind(id) {
            Kind::Root | Kind::Folder => files::Shape::Folder,
            Kind::File => files::Shape::File,
            Kind::Other => files::Shape::Other,
        }
    }

    fn kind(&self, id: u32) -> Kind {
        match self.flags[id as usize] & KIND_BITS {
            0 => Kind::Root,
            1 => Kind::Folder,
            2 => Kind::File,
            _ => Kind::Other,
        }
    }

    fn alive(&self, id: u32) -> bool {
        self.flags[id as usize] & ALIVE != 0
    }

    fn span(starts: &[u32], end: usize, id: u32) -> std::ops::Range<usize> {
        let at = id as usize;
        let to = starts.get(at + 1).map_or(end, |next| *next as usize);
        starts[at] as usize..to
    }

    fn name(&self, id: u32) -> &str {
        let span = Self::span(&self.name_at, self.names.len(), id);
        std::str::from_utf8(&self.names[span]).unwrap_or_default()
    }

    fn folded_name(&self, id: u32) -> &[u8] {
        let span = Self::span(&self.folded_at, self.folded.len(), id);
        &self.folded[span.start..span.end - 1]
    }

    fn children(&self, folder: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(
            Some(self.first_child[folder as usize]).filter(|first| *first != NONE),
            |at| Some(self.next_sibling[*at as usize]).filter(|next| *next != NONE),
        )
    }

    pub fn path(&self, id: u32) -> String {
        let mut parts = Vec::new();
        let mut at = id;
        while at != NONE {
            parts.push(self.name(at));
            at = self.parent[at as usize];
        }
        parts.reverse();
        parts.join("/")
    }

    fn opens(&self, id: u32) -> bool {
        self.alive(id)
            && self.flags[id as usize] & (FOREIGN | WITHHELD) == 0
            && match self.kind(id) {
                Kind::Root => true,
                Kind::Folder => files::opened(self.name(id)),
                Kind::File | Kind::Other => false,
            }
    }

    fn scan(&mut self, folder: u32) {
        let path = self.path(folder);
        if self.holds_back(Path::new(&path)) {
            self.mark(folder, WITHHELD | BLOCKED);
            return;
        }
        let changed_at = changed_now(Path::new(&path));
        match read_tree(Path::new(&path), folder == 0, self.device, &self.withheld) {
            Some(trees) => {
                self.note_changed(folder, changed_at);
                self.graft(folder, trees);
            }
            None => self.mark(folder, BLOCKED),
        }
    }

    fn mark(&mut self, id: u32, flags: u8) {
        self.flags[id as usize] |= flags;
        if flags & BLOCKED != 0 && self.blocked.insert(id) || flags & FOREIGN != 0 {
            self.blocked_paths.take();
        }
    }

    fn unblock(&mut self, id: u32) {
        self.flags[id as usize] &= !BLOCKED;
        if self.blocked.remove(&id) {
            self.blocked_paths.take();
        }
    }

    fn graft(&mut self, folder: u32, trees: Vec<Tree>) {
        let first = offset(self.parent.len());
        each_graft(folder, trees, |graft| self.put(&graft, first));
    }

    fn kill_below(&mut self, id: u32) {
        let mut waiting = vec![id];
        while let Some(at) = waiting.pop() {
            self.kill(at);
            waiting.extend(self.children(at));
        }
    }

    fn kill(&mut self, id: u32) {
        if self.alive(id) {
            self.flags[id as usize] &= !ALIVE;
            if self.blocked.remove(&id) || self.flags[id as usize] & FOREIGN != 0 {
                self.blocked_paths.take();
            }
            self.dead += 1;
        }
    }

    fn child(&self, folder: u32, name: &str) -> Option<u32> {
        self.children(folder)
            .find(|child| self.name(*child) == name)
            .or_else(|| {
                let wanted = loosely(name);
                self.children(folder)
                    .find(|child| loosely(self.name(*child)) == wanted)
            })
    }

    pub fn tracks(&self, path: &Path) -> bool {
        let found = self.locate(path);
        found != NONE && Path::new(&self.path(found)) == path
    }

    pub fn folders_in(&self, path: &Path) -> Vec<PathBuf> {
        let found = self.locate(path);
        if found == NONE || Path::new(&self.path(found)) != path {
            return Vec::new();
        }
        self.children(found)
            .filter(|child| {
                self.kind(*child) == Kind::Folder
                    && !self.withheld_at(*child)
                    && files::opened(self.name(*child))
            })
            .map(|child| path.join(self.name(child)))
            .collect()
    }

    fn locate(&self, path: &Path) -> u32 {
        let drive = files::icloud_drive(&self.home);
        let (mut at, rest) = match path.strip_prefix(&drive) {
            Ok(rest) => (1, rest),
            Err(_) => match path.strip_prefix(&self.home) {
                Ok(rest) => (0, rest),
                Err(_) => return NONE,
            },
        };
        for part in rest.components() {
            let Component::Normal(name) = part else {
                return NONE;
            };
            let Some(name) = name.to_str() else {
                return NONE;
            };
            match self.child(at, name) {
                Some(child) => at = child,
                None if self.opens(at) && files::listed(name, at == 0) => break,
                None => return NONE,
            }
        }
        at
    }

    fn start(&self, path: &Path) -> Option<Start> {
        let found = self.locate(path);
        if found == NONE {
            return None;
        }
        let mut chain = vec![found];
        while let Some(&last) = chain.last() {
            if self.kind(last) == Kind::Root {
                break;
            }
            chain.push(self.parent[last as usize]);
        }
        chain.reverse();
        Some(Start {
            generation: self.generation,
            device: self.device,
            withheld: self.withheld.clone(),
            chain: chain.into_iter().map(|id| (id, self.path(id))).collect(),
        })
    }

    fn facts(&self, folder: u32) -> Facts {
        Facts {
            path: self.path(folder),
            alive: self.alive(folder),
            withheld: self.withheld_at(folder),
            foreign: self.flags[folder as usize] & FOREIGN != 0,
            opens: self.opens(folder),
            blocked: self.blocked_at(folder),
            root: self.kind(folder) == Kind::Root,
            listed_at: self.changed_when_listed(folder),
        }
    }

    fn subfolders(&self, folder: u32) -> Vec<u32> {
        self.children(folder)
            .filter(|child| self.kind(*child) == Kind::Folder)
            .collect()
    }

    fn known_inside(&self, folder: u32) -> HashMap<Listed, (u32, Option<u64>)> {
        self.children(folder)
            .map(|child| {
                let listed_at = (!self.blocked_at(child)).then(|| self.changed_when_listed(child));
                (self.listed(child), (child, listed_at))
            })
            .collect()
    }

    pub fn refresh(&mut self, path: &Path, deep: bool) -> bool {
        let changes = self.changes(path, deep);
        self.apply(changes)
    }

    pub fn recheck(&mut self, path: &Path) -> bool {
        let changes = Self::changes_through(self, path, false, false);
        self.apply(changes)
    }

    pub fn changes(&self, path: &Path, deep: bool) -> Changes {
        Self::changes_in(self, path, deep)
    }

    pub fn changes_in(view: &impl Look, path: &Path, deep: bool) -> Changes {
        Self::changes_through(view, path, deep, true)
    }

    fn changes_through(view: &impl Look, path: &Path, deep: bool, trusting_dates: bool) -> Changes {
        let Some(Start {
            generation,
            device,
            withheld,
            chain,
        }) = view.look(|names| names.start(path)).flatten()
        else {
            return Changes::default();
        };
        let first = first_on_disk(&chain);
        let reader = Reader {
            view,
            device,
            withheld: &withheld,
        };
        let mut compared = Vec::new();
        let mut also_read = Vec::new();
        let mut waiting = vec![(first, deep)];
        while let Some((folder, inherited)) = waiting.pop() {
            let Some(facts) = view.look(|names| names.facts(folder)) else {
                break;
            };
            if facts.withheld {
                continue;
            }
            let on_disk = facts.on_disk(device);
            if facts.foreign && facts.alive && !on_disk.foreign && on_disk.folder {
                let (mut again, _) = reader.compare(folder, &facts);
                again.anew = true;
                again.local = true;
                compared.push(again);
                continue;
            }
            if !facts.opens {
                continue;
            }
            if on_disk.foreign {
                compared.push(Compared {
                    folder,
                    changed_at: 0,
                    on_disk: Some(Vec::new()),
                    anew: true,
                    foreign: true,
                    local: false,
                });
                continue;
            }
            let changed = on_disk.changed_since(facts.listed_at);
            let deep_here = inherited || (changed && on_disk.changed_itself);
            let reported = folder == first && (deep || !trusting_dates);
            let mut readable = true;
            if reported || changed || facts.blocked {
                let (read, changed_inside) = reader.compare(folder, &facts);
                readable = read.on_disk.is_some();
                compared.push(read);
                if !deep_here {
                    waiting.extend(changed_inside.into_iter().map(|child| (child, false)));
                }
                if !inherited && (folder != first || deep_here) {
                    also_read.push((PathBuf::from(facts.path), deep_here));
                }
            }
            if deep_here && readable {
                let inside = view.look(|names| names.subfolders(folder));
                waiting.extend(inside.into_iter().flatten().map(|child| (child, true)));
            }
        }
        Changes(compared, generation, also_read)
    }

    fn blocked_at(&self, id: u32) -> bool {
        self.flags[id as usize] & BLOCKED != 0
    }

    fn listed(&self, id: u32) -> Listed {
        Listed {
            name: self.name(id).to_owned(),
            kind: self.kind(id),
            inode: self.inode[id as usize],
            foreign: self.flags[id as usize] & FOREIGN != 0,
        }
    }

    pub fn apply(&mut self, changes: Changes) -> bool {
        let mut plan = Plan::from(changes);
        while self.prepare(&mut plan) {
            self.carry_out(&mut plan, usize::MAX);
        }
        if self.wants_compacting() {
            *self = self.compacted();
        }
        plan.changed()
    }

    pub fn prepare(&self, plan: &mut Plan) -> bool {
        loop {
            if plan.edit.as_ref().is_some_and(|edit| !edit.done()) {
                return true;
            }
            plan.edit = None;
            if plan.generation != self.generation {
                plan.waiting.clear();
                return false;
            }
            let Some(compared) = plan.waiting.pop() else {
                return false;
            };
            if self.alive(compared.folder) && !self.withheld_at(compared.folder) {
                plan.edit = Some(self.edit(compared));
            }
        }
    }

    fn edit(&self, compared: Compared) -> Edit {
        let Compared {
            folder,
            changed_at,
            on_disk,
            anew,
            foreign,
            local,
        } = compared;
        let readable = on_disk.is_some();
        let (kept, doomed, grafts) = match on_disk {
            Some(on_disk) => self.sort_out(folder, on_disk, anew),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        Edit {
            folder,
            changed_at,
            readable,
            foreign,
            local,
            begun: false,
            kept,
            doomed,
            grafts,
            grafted: 0,
            first: NONE,
        }
    }

    fn sort_out(
        &self,
        folder: u32,
        on_disk: Vec<Tree>,
        anew: bool,
    ) -> (Vec<u32>, Vec<u32>, Vec<Graft>) {
        let present: HashMap<Key, usize> = if anew {
            HashMap::new()
        } else {
            on_disk
                .iter()
                .enumerate()
                .map(|(at, tree)| (Key::of(&tree.listed), at))
                .collect()
        };
        let mut matched = vec![false; on_disk.len()];
        let mut kept = Vec::new();
        let mut gone = Vec::new();
        for child in self.children(folder) {
            if self.kind(child) == Kind::Root {
                kept.push(child);
            } else if let Some(&at) = present.get(&self.key(child)) {
                matched[at] = true;
                kept.push(child);
            } else {
                gone.push(child);
            }
        }
        let mut doomed = Vec::new();
        while let Some(at) = gone.pop() {
            doomed.push(at);
            gone.extend(self.children(at));
        }
        let added = on_disk
            .into_iter()
            .zip(matched)
            .filter(|(_, matched)| !matched)
            .map(|(tree, _)| tree)
            .collect();
        (kept, doomed, grafts(folder, added))
    }

    fn key(&self, id: u32) -> Key<'_> {
        Key {
            name: self.name(id),
            kind: self.kind(id),
            inode: self.inode[id as usize],
            foreign: self.flags[id as usize] & FOREIGN != 0,
        }
    }

    pub fn carry_out(&mut self, plan: &mut Plan, most: usize) {
        let Some(edit) = plan.edit.as_mut() else {
            return;
        };
        if !edit.begun {
            plan.changed |= self.begin(edit);
        }
        let mut left = most;
        while left > 0
            && let Some(id) = edit.doomed.pop()
        {
            self.kill(id);
            left -= 1;
        }
        while left > 0 && edit.doomed.is_empty() && edit.grafted < edit.grafts.len() {
            self.put(&edit.grafts[edit.grafted], edit.first);
            edit.grafted += 1;
            left -= 1;
        }
    }

    fn begin(&mut self, edit: &mut Edit) -> bool {
        edit.begun = true;
        edit.first = offset(self.parent.len());
        let folder = edit.folder;
        let mut changed = false;
        if edit.foreign {
            changed |= self.flags[folder as usize] & FOREIGN == 0;
            self.flags[folder as usize] |= FOREIGN;
            self.blocked_paths.take();
        }
        if edit.local {
            self.flags[folder as usize] &= !FOREIGN;
            self.blocked_paths.take();
            changed = true;
        }
        if !edit.readable {
            self.note_changed(folder, 0);
            changed |= !self.blocked_at(folder);
            self.mark(folder, BLOCKED);
            return changed;
        }
        self.note_changed(folder, edit.changed_at);
        changed |= self.blocked_at(folder);
        self.unblock(folder);
        changed |= !edit.doomed.is_empty() || !edit.grafts.is_empty();
        self.first_child[folder as usize] = NONE;
        for child in std::mem::take(&mut edit.kept).into_iter().rev() {
            self.next_sibling[child as usize] = self.first_child[folder as usize];
            self.first_child[folder as usize] = child;
        }
        changed
    }

    fn put(&mut self, graft: &Graft, first: u32) {
        let parent = match graft.parent {
            Parent::Known(id) => id,
            Parent::Grafted(at) => first + offset(at),
        };
        let child = self.push_folded(parent, graft.kind, &graft.name, &graft.folded, graft.inode);
        if graft.flags != 0 {
            self.mark(child, graft.flags);
        }
        if graft.changed_at != 0 {
            self.note_changed(child, graft.changed_at);
        }
    }

    pub fn wants_compacting(&self) -> bool {
        self.dead > self.parent.len() / 2
    }

    pub fn block(&mut self, path: &Path) {
        let id = self.locate(path);
        if id != NONE && Path::new(&self.path(id)) == path {
            self.mark(id, BLOCKED);
        }
    }

    pub fn readable(&self, path: &Path) -> Option<bool> {
        let id = self.exactly(path);
        (id != NONE && !self.withheld_at(id)).then(|| !self.blocked_at(id))
    }

    pub fn blocked(&self) -> &[String] {
        self.blocked_paths()
    }

    pub fn blocked_paths(&self) -> &Arc<[String]> {
        self.blocked_paths.get_or_init(|| {
            #[cfg(test)]
            EXAMINED.with(|examined| examined.set(examined.get() + self.blocked.len()));
            let mounted = (0..offset(self.flags.len())).filter(|id| {
                self.flags[*id as usize] & FOREIGN != 0
                    && self.alive(*id)
                    && self.kind(*id) == Kind::Folder
            });
            self.blocked
                .iter()
                .copied()
                .chain(mounted)
                .map(|id| self.path(id))
                .collect()
        })
    }

    pub fn paths(&self) -> impl Iterator<Item = String> + '_ {
        (0..offset(self.parent.len()))
            .filter(|id| self.alive(*id) && self.kind(*id) != Kind::Root)
            .map(|id| self.path(id))
    }

    pub fn drift(&self, fresh: &Self) -> Drift {
        let held: HashSet<u64> = self.paths().map(|path| hashed(&path)).collect();
        let mut on_disk = HashSet::with_capacity(fresh.len());
        let missing = fresh
            .paths()
            .filter(|path| {
                let hash = hashed(path);
                on_disk.insert(hash);
                !held.contains(&hash)
            })
            .collect();
        let extra = self
            .paths()
            .filter(|path| !on_disk.contains(&hashed(path)))
            .collect();
        Drift {
            missing,
            extra,
            entries: held.len(),
            cleared: 0,
        }
    }

    pub fn search(&self, query: &str, most: usize, leave_out: &[String]) -> Vec<Hit> {
        let left_out: Vec<u32> = leave_out
            .iter()
            .map(|path| self.locate(Path::new(path)))
            .filter(|id| *id != NONE)
            .collect();
        self.search_leaving(query, most, left_out)
    }

    pub fn search_readable(&self, query: &str, most: usize, also: &[PathBuf]) -> Vec<Hit> {
        let left_out: Vec<u32> = self
            .blocked
            .iter()
            .copied()
            .chain(also.iter().map(|path| self.exactly(path)))
            .filter(|id| *id != NONE)
            .collect();
        self.search_leaving(query, most, left_out)
    }

    fn search_leaving(&self, query: &str, most: usize, mut left_out: Vec<u32>) -> Vec<Hit> {
        left_out.sort_unstable();
        left_out.dedup();
        let mut seen = HashSet::new();
        let words: Vec<memmem::Finder> = query
            .split_whitespace()
            .map(fold)
            .filter(|word| !word.is_empty() && seen.insert(word.clone()))
            .map(|word| memmem::Finder::new(word.as_bytes()).into_owned())
            .collect();
        let Some(longest) = words.iter().map(|word| word.needle().len()).max() else {
            return Vec::new();
        };
        let wanted = Wanted {
            words: &words,
            query: &fold(query),
            left_out: &left_out,
        };
        let mut best = Best {
            most,
            kept: Vec::new(),
            worst: None,
        };
        for (at, word) in words.iter().enumerate() {
            if word.needle().len() == longest {
                self.scan_for(at, &wanted, &mut best);
            }
        }
        best.trim();
        best.kept.sort_unstable_by(best_first);
        best.kept
            .into_iter()
            .map(|(closeness, _, id)| Hit {
                path: self.path(id),
                shape: self.shape(id),
                closeness,
            })
            .collect()
    }

    fn scan_for(&self, at: usize, wanted: &Wanted, best: &mut Best) {
        let word = &wanted.words[at];
        let earlier: Vec<&memmem::Finder> = wanted.words[..at]
            .iter()
            .filter(|earlier| earlier.needle().len() == word.needle().len())
            .collect();
        let mut above = Above::default();
        let mut end = 0;
        let mut id = 0;
        for found in word.find_iter(&self.folded) {
            if found < end {
                continue;
            }
            id = self.owner(id, found);
            end = Self::span(&self.folded_at, self.folded.len(), id).end;
            if found + word.needle().len() >= end || !self.alive(id) || self.kind(id) == Kind::Root
            {
                continue;
            }
            let name = self.folded_name(id);
            if earlier.iter().any(|earlier| earlier.find(name).is_some()) {
                continue;
            }
            let parent = self.parent[id as usize];
            if above.folder != parent {
                self.look_above(parent, wanted, &mut above);
            }
            if above.left_out {
                continue;
            }
            let at_most = match named_by(name, at, wanted.words, &above.holds) {
                Some(true) => files::closeness_at_most(name, wanted.query),
                Some(false) => 0,
                None => continue,
            };
            let depth = above.depth + 1;
            if !best.would_keep(&(at_most, depth, id)) {
                continue;
            }
            let closeness = if at_most == 2 {
                let name = std::str::from_utf8(name).unwrap_or_default();
                files::closeness_of_folded(name, wanted.query)
            } else {
                at_most
            };
            best.keep((closeness, depth, id));
        }
    }

    fn look_above(&self, folder: u32, wanted: &Wanted, above: &mut Above) {
        above.folder = folder;
        above.depth = 0;
        above.left_out = false;
        above.holds.clear();
        above.holds.resize(wanted.words.len(), false);
        let mut at = folder;
        while at != NONE {
            above.depth += 1;
            above.left_out |= wanted.left_out.binary_search(&at).is_ok();
            if wanted.words.len() > 1 {
                let name = self.folded_name(at);
                for (word, held) in wanted.words.iter().zip(&mut above.holds) {
                    *held = *held || word.find(name).is_some();
                }
            }
            at = self.parent[at as usize];
        }
    }

    fn owner(&self, after: u32, at: usize) -> u32 {
        let at = offset(at);
        let rest = &self.folded_at[after as usize..];
        let near = rest.len().min(16);
        let ahead = match rest[..near].partition_point(|start| *start <= at) {
            inside if inside < near => inside,
            _ => near + rest[near..].partition_point(|start| *start <= at),
        };
        after + offset(ahead.saturating_sub(1))
    }

    fn live_in_order(&self) -> (Vec<u32>, Vec<u32>) {
        let mut order = Vec::with_capacity(self.len());
        let mut renumbered = vec![NONE; self.parent.len()];
        let mut waiting = vec![0];
        while let Some(old) = waiting.pop() {
            renumbered[old as usize] = offset(order.len());
            order.push(old);
            waiting.extend(self.children(old));
        }
        (order, renumbered)
    }

    pub fn compacted(&self) -> Self {
        let mut fresh = Self {
            home: self.home.clone(),
            device: self.device,
            ..Self::default()
        };
        let (order, renumbered) = self.live_in_order();
        for old in order {
            let parent = self.parent[old as usize];
            let parent = if parent == NONE {
                NONE
            } else {
                renumbered[parent as usize]
            };
            let new = fresh.push(
                parent,
                self.kind(old),
                self.name(old),
                self.inode[old as usize],
            );
            fresh.mark(
                new,
                self.flags[old as usize] & (BLOCKED | FOREIGN | WITHHELD),
            );
            fresh.note_changed(new, self.changed_when_listed(old));
        }
        fresh.withheld.clone_from(&self.withheld);
        fresh.generation = self.generation + 1;
        fresh.shrink();
        fresh
    }

    pub fn write(&self, stamp: &Stamp, mut out: impl Write) -> io::Result<()> {
        let mut body = Vec::new();
        self.write_body(stamp, &mut body)?;
        out.write_all(MAGIC)?;
        out.write_all(&VERSION.to_le_bytes())?;
        out.write_all(&body)?;
        out.write_all(&crc32fast::hash(&body).to_le_bytes())?;
        out.flush()
    }

    fn write_body(&self, stamp: &Stamp, out: &mut Vec<u8>) -> io::Result<()> {
        let (order, renumbered) = self.live_in_order();
        out.write_all(&stamp.home.to_le_bytes())?;
        out.write_all(&stamp.drive.to_le_bytes())?;
        out.write_all(&offset(stamp.history.len()).to_le_bytes())?;
        out.write_all(stamp.history.as_bytes())?;
        out.write_all(&offset(order.len()).to_le_bytes())?;
        for old in order {
            let parent = self.parent[old as usize];
            let parent = if parent == NONE {
                NONE
            } else {
                renumbered[parent as usize]
            };
            let name = self.name(old).as_bytes();
            out.write_all(&parent.to_le_bytes())?;
            out.write_all(&[self.flags[old as usize] & KEPT_FLAGS])?;
            out.write_all(&self.inode[old as usize].to_le_bytes())?;
            out.write_all(&offset(name.len()).to_le_bytes())?;
            out.write_all(name)?;
            if matches!(self.kind(old), Kind::Root | Kind::Folder) {
                out.write_all(&self.changed_when_listed(old).to_le_bytes())?;
            }
        }
        Ok(())
    }

    pub fn read(mut from: impl Read) -> io::Result<(Self, Stamp)> {
        let mut saved = Vec::new();
        from.read_to_end(&mut saved)?;
        let header = [MAGIC.as_slice(), &VERSION.to_le_bytes()].concat();
        let Some(body) = saved.strip_prefix(header.as_slice()) else {
            return Err(broken("not a Raiden name index"));
        };
        let Some((body, sum)) = body.split_last_chunk::<4>() else {
            return Err(broken("the index is cut short"));
        };
        if crc32fast::hash(body) != u32::from_le_bytes(*sum) {
            return Err(broken("the index is damaged"));
        }
        let mut from = body;
        let read = Self::read_body(&mut from)?;
        if !from.is_empty() {
            return Err(broken("the index runs on after its last entry"));
        }
        Ok(read)
    }

    fn read_body(mut from: &mut &[u8]) -> io::Result<(Self, Stamp)> {
        let home = read_u64(&mut from)?;
        let drive = read_u64(&mut from)?;
        let history = read_string(&mut from)?;
        let stamp = Stamp {
            home,
            drive,
            history,
        };
        let count = read_u32(&mut from)?;
        let mut names = Self::default();
        for id in 0..count {
            let parent = read_u32(&mut from)?;
            let mut flags = [0];
            from.read_exact(&mut flags)?;
            let kind = Kind::from_code(flags[0] & KIND_BITS)?;
            let inode = read_u64(&mut from)?;
            let name = read_string(&mut from)?;
            let in_order = if id == 0 { parent == NONE } else { parent < id };
            if !in_order {
                return Err(broken("an entry comes before its folder"));
            }
            if id == 0 {
                names.home.clone_from(&name);
                names.device = device_of(&name);
            }
            let roots_first = match id {
                0 => kind == Kind::Root,
                1 => kind == Kind::Root && name == Self::drive_name(&names.home),
                _ => kind != Kind::Root,
            };
            if !roots_first {
                return Err(broken("the index does not start with its two roots"));
            }
            let new = names.push(parent, kind, &name, inode);
            names.mark(new, flags[0] & (BLOCKED | FOREIGN | WITHHELD));
            if matches!(kind, Kind::Root | Kind::Folder) {
                names.note_changed(new, read_u64(&mut from)?);
            }
        }
        if names.parent.len() < 2 {
            return Err(broken("the index has no roots"));
        }
        names.withheld = (0..offset(names.parent.len()))
            .filter(|id| names.withheld_at(*id))
            .map(|id| PathBuf::from(names.path(id)))
            .collect();
        names.shrink();
        Ok((names, stamp))
    }
}

impl From<Changes> for Plan {
    fn from(Changes(mut waiting, generation, _): Changes) -> Self {
        waiting.reverse();
        Self {
            generation,
            waiting,
            edit: None,
            changed: false,
        }
    }
}

impl Plan {
    pub fn changed(&self) -> bool {
        self.changed
    }
}

impl Edit {
    fn done(&self) -> bool {
        self.begun && self.doomed.is_empty() && self.grafted == self.grafts.len()
    }
}

fn grafts(folder: u32, trees: Vec<Tree>) -> Vec<Graft> {
    let mut grafts = Vec::new();
    each_graft(folder, trees, |graft| grafts.push(graft));
    grafts
}

fn each_graft(folder: u32, trees: Vec<Tree>, mut each: impl FnMut(Graft)) {
    let mut count = 0;
    let mut waiting = vec![(Parent::Known(folder), trees)];
    while let Some((parent, trees)) = waiting.pop() {
        for tree in trees {
            let Listed {
                name,
                kind,
                inode,
                foreign,
            } = tree.listed;
            let mut flags = if foreign { FOREIGN } else { 0 };
            let mut changed_at = 0;
            if tree.withheld {
                flags |= WITHHELD | BLOCKED;
            } else {
                match tree.inside {
                    Some(inside) => {
                        changed_at = tree.changed_at;
                        waiting.push((Parent::Grafted(count), inside));
                    }
                    None => flags |= BLOCKED,
                }
            }
            count += 1;
            each(Graft {
                parent,
                kind,
                inode,
                folded: fold(&name),
                name,
                flags,
                changed_at,
            });
        }
    }
}

fn hashed(path: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

impl Drift {
    pub fn confirmed(self, live: &Names) -> Self {
        let on_disk = |path: &String| std::fs::symlink_metadata(path).is_ok();
        let held = |path: &String| live.tracks(Path::new(path));
        let unreadable = live.blocked();
        let hidden = |path: &String| {
            unreadable.iter().any(|folder| {
                path != folder && protected::inside(Path::new(path), Path::new(folder))
            })
        };
        let before = self.missing.len() + self.extra.len();
        let missing: Vec<String> = self
            .missing
            .into_iter()
            .filter(|path| !hidden(path) && on_disk(path) && !held(path))
            .collect();
        let extra: Vec<String> = self
            .extra
            .into_iter()
            .filter(|path| !hidden(path) && !on_disk(path) && held(path))
            .collect();
        Self {
            cleared: self.cleared + before - missing.len() - extra.len(),
            missing,
            extra,
            entries: self.entries,
        }
    }
}

fn read_u32(from: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_string(from: &mut impl Read) -> io::Result<String> {
    let length = read_u32(from)? as usize;
    if length > u16::MAX as usize {
        return Err(broken("a name is too long"));
    }
    let mut bytes = vec![0; length];
    from.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| broken("a name is not UTF-8"))
}

fn read_u64(from: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    from.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn stamp(found: &std::fs::Metadata) -> u64 {
    found
        .ctime()
        .cast_unsigned()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(found.ctime_nsec().cast_unsigned())
}

fn changed_itself(found: &std::fs::Metadata) -> bool {
    (found.ctime(), found.ctime_nsec()) != (found.mtime(), found.mtime_nsec())
}

fn changed_now(folder: &Path) -> u64 {
    std::fs::symlink_metadata(folder)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .map_or(0, |found| stamp(&found))
}

fn device_of(path: &str) -> u64 {
    std::fs::metadata(path).map_or(0, |found| found.dev())
}

#[cfg(test)]
thread_local! {
    static LISTED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    static EXAMINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn listing(folder: &Path, at_home: bool, device: u64) -> Option<Vec<(Listed, u64)>> {
    #[cfg(test)]
    LISTED.with(|listed| listed.borrow_mut().push(folder.to_owned()));
    crate::reads::listing(folder);
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if gone(&error) => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut listed = Vec::new();
    for entry in entries {
        let entry = entry.ok()?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name == NEVER_INDEX {
            return Some(Vec::new());
        }
        if !files::listed(&name, at_home) {
            continue;
        }
        let file_type = entry.file_type().ok()?;
        let kind = if file_type.is_dir() {
            Kind::Folder
        } else if file_type.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let (inode, foreign, changed_at) = if kind == Kind::Folder && files::opened(&name) {
            let found = entry.metadata().ok();
            let device_here = found.as_ref().map_or(device, MetadataExt::dev);
            (
                entry.ino(),
                device_here != device,
                found.as_ref().map_or(0, stamp),
            )
        } else if kind == Kind::Folder {
            (entry.ino(), false, 0)
        } else {
            (0, false, 0)
        };
        listed.push((
            Listed {
                name,
                kind,
                inode,
                foreign,
            },
            changed_at,
        ));
    }
    Some(listed)
}

fn withholds(withheld: &[PathBuf], path: &Path) -> bool {
    withheld.iter().any(|kept| same_place(kept, path))
}

fn still_a_folder(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

fn descends(listed: &Listed) -> bool {
    listed.kind == Kind::Folder && !listed.foreign && files::opened(&listed.name)
}

fn gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

impl Tree {
    fn empty(listed: Listed) -> Self {
        Self {
            listed,
            changed_at: 0,
            inside: Some(Vec::new()),
            withheld: false,
        }
    }

    fn withheld(listed: Listed) -> Self {
        Self {
            listed,
            changed_at: 0,
            inside: None,
            withheld: true,
        }
    }
}

fn first_on_disk(chain: &[(u32, String)]) -> u32 {
    let mut kept = chain[0].0;
    for (at, path) in chain.iter().skip(1) {
        if !still_a_folder(path) {
            break;
        }
        kept = *at;
    }
    kept
}

impl<V: Look> Reader<'_, V> {
    fn compare(&self, folder: u32, facts: &Facts) -> (Compared, Vec<u32>) {
        let path = Path::new(&facts.path);
        let anew = facts.blocked;
        self.view.listing(path);
        let changed_at = changed_now(path);
        let Some(listed) = listing(path, folder == 0, self.device) else {
            let unreadable = Compared {
                folder,
                changed_at: 0,
                on_disk: None,
                anew: false,
                foreign: false,
                local: false,
            };
            return (unreadable, Vec::new());
        };
        let known = if anew {
            HashMap::new()
        } else {
            self.view
                .look(|names| names.known_inside(folder))
                .unwrap_or_default()
        };
        let mut changed_inside = Vec::new();
        let on_disk = listed
            .into_iter()
            .map(|(listed, changed_at)| {
                if let Some(&(child, listed_at)) = known.get(&listed) {
                    if descends(&listed) && listed_at.is_some_and(|at| at != changed_at) {
                        changed_inside.push(child);
                    }
                    return Tree::empty(listed);
                }
                if descends(&listed) {
                    let inside = path.join(&listed.name);
                    if withholds(self.withheld, &inside) {
                        return Tree::withheld(listed);
                    }
                    Tree {
                        inside: read_tree(&inside, false, self.device, self.withheld),
                        listed,
                        changed_at,
                        withheld: false,
                    }
                } else {
                    Tree::empty(listed)
                }
            })
            .collect();
        let read = Compared {
            folder,
            changed_at,
            on_disk: Some(on_disk),
            anew,
            foreign: false,
            local: false,
        };
        (read, changed_inside)
    }
}

fn read_tree(folder: &Path, at_home: bool, device: u64, withheld: &[PathBuf]) -> Option<Vec<Tree>> {
    let trees = listing(folder, at_home, device)?
        .into_iter()
        .map(|(listed, changed_at)| {
            if !descends(&listed) {
                return Tree::empty(listed);
            }
            let inside = folder.join(&listed.name);
            if withholds(withheld, &inside) {
                return Tree::withheld(listed);
            }
            Tree {
                inside: read_tree(&inside, false, device, withheld),
                listed,
                changed_at,
                withheld: false,
            }
        })
        .collect();
    Some(trees)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::SystemTime;

    struct Home(PathBuf);

    impl Home {
        fn new(label: &str) -> Self {
            let unique = format!(
                "raiden-names-{label}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            );
            let folder = std::env::temp_dir().join(unique);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder.canonicalize().unwrap())
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn file(&self, relative: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, relative).unwrap();
            path
        }

        fn folder(&self, relative: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn found(names: &Names, query: &str) -> Vec<String> {
        let home = format!("{}/", names.home());
        names
            .search(query, 5000, &[])
            .into_iter()
            .map(|hit| hit.path.trim_start_matches(&home).to_owned())
            .collect()
    }

    #[test]
    fn finds_files_and_folders_by_any_part_of_their_name() {
        let home = Home::new("parts");
        home.file("Code/lantern/AGENTS.md");
        home.file("Documents/Release notes.pdf");
        let names = Names::build(home.path());
        assert_eq!(found(&names, "agents"), ["Code/lantern/AGENTS.md"]);
        assert_eq!(found(&names, "lease no"), ["Documents/Release notes.pdf"]);
        assert_eq!(found(&names, "antern"), ["Code/lantern"]);
        assert!(found(&names, "nowhere").is_empty());
    }

    #[test]
    fn a_word_can_be_in_a_folder_above_when_the_longest_is_in_the_name() {
        let home = Home::new("words");
        home.file("Code/raiden/README.md");
        home.file("Code/lantern/README.md");
        home.file("Notes/deep/er/myraidenreadme.txt");
        let names = Names::build(home.path());
        let wanted = ["Notes/deep/er/myraidenreadme.txt", "Code/raiden/README.md"];
        assert_eq!(found(&names, "raiden readme"), wanted);
        assert_eq!(found(&names, "readme raiden"), wanted);
        assert_eq!(found(&names, "lant readme"), ["Code/lantern/README.md"]);
    }

    #[test]
    fn the_longest_word_must_be_in_the_name_itself() {
        let home = Home::new("longest");
        home.file("Code/raiden/notes.md");
        home.file("Code/raiden/raiden.md");
        let names = Names::build(home.path());
        assert_eq!(found(&names, "raiden md"), ["Code/raiden/raiden.md"]);
        assert!(found(&names, "notes raiden").is_empty());
    }

    #[test]
    fn the_home_and_icloud_drive_names_never_count_as_folders_above() {
        let home = Home::new("homeword");
        home.file("notes.md");
        home.file("Library/Mobile Documents/com~apple~CloudDocs/notes.md");
        let names = Names::build(home.path());
        for query in [
            "homeword notes",
            "clouddocs notes",
            "mobile notes",
            "library notes",
        ] {
            assert!(found(&names, query).is_empty(), "{query}");
        }
    }

    #[test]
    fn case_and_accents_do_not_matter() {
        let home = Home::new("accents");
        home.file("Música/Canción Final.mp3");
        let names = Names::build(home.path());
        assert_eq!(found(&names, "cancion"), ["Música/Canción Final.mp3"]);
        assert_eq!(found(&names, "MUSICA"), ["Música"]);
        assert_eq!(found(&names, "canción"), ["Música/Canción Final.mp3"]);
    }

    #[test]
    fn dotted_capitals_fold_like_their_plain_letters() {
        let home = Home::new("dotted");
        home.file("İstanbul.pdf");
        let names = Names::build(home.path());
        assert_eq!(found(&names, "istanbul"), ["İstanbul.pdf"]);
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_folder_macos_will_not_open_keeps_what_was_known_and_says_so() {
        let home = Home::new("blocked");
        home.file("Documents/plan.txt");
        let documents = home.0.join("Documents");
        let mut names = Names::build(home.path());
        assert!(names.blocked().is_empty());
        set_mode(&documents, 0o000);
        names.refresh(&documents, false);
        let blocked = names.blocked();
        set_mode(&documents, 0o755);
        assert_eq!(blocked, [documents.to_str().unwrap()]);
        assert_eq!(found(&names, "plan"), ["Documents/plan.txt"]);
        home.file("Documents/later.txt");
        names.refresh(&documents, false);
        assert!(names.blocked().is_empty());
        assert_eq!(found(&names, "later"), ["Documents/later.txt"]);
    }

    #[test]
    fn a_folder_blocked_from_the_start_is_reported() {
        let home = Home::new("blocked-start");
        home.file("Desktop/x.txt");
        let desktop = home.0.join("Desktop");
        set_mode(&desktop, 0o000);
        let names = Names::build(home.path());
        let mut saved = Vec::new();
        names.write(&Stamp::default(), &mut saved).unwrap();
        set_mode(&desktop, 0o755);
        assert_eq!(names.blocked(), [desktop.to_str().unwrap()]);
        let (loaded, _) = Names::read(saved.as_slice()).unwrap();
        assert_eq!(loaded.blocked(), [desktop.to_str().unwrap()]);
    }

    #[test]
    fn reading_changes_alters_nothing_until_they_are_applied() {
        let home = Home::new("two-steps");
        home.file("Docs/old.txt");
        let mut names = Names::build(home.path());
        fs::remove_file(home.0.join("Docs/old.txt")).unwrap();
        home.file("Docs/Sub/new.txt");
        let changes = names.changes(&home.0.join("Docs"), false);
        assert_eq!(found(&names, "old"), ["Docs/old.txt"]);
        assert!(found(&names, "new").is_empty());
        names.apply(changes);
        assert!(found(&names, "old").is_empty());
        assert_eq!(found(&names, "new"), ["Docs/Sub/new.txt"]);
    }

    #[test]
    fn half_of_a_big_folder_deleted_leaves_exactly_the_other_half() {
        let home = Home::new("half");
        for at in 0..2000 {
            home.file(&format!("Photos/img-{at:04}.jpg"));
        }
        let mut names = Names::build(home.path());
        for at in (0..2000).step_by(2) {
            fs::remove_file(home.0.join(format!("Photos/img-{at:04}.jpg"))).unwrap();
        }
        names.refresh(&home.0.join("Photos"), false);
        let mut left: Vec<String> = found(&names, "img-");
        left.sort();
        let wanted: Vec<String> = (1..2000)
            .step_by(2)
            .map(|at| format!("Photos/img-{at:04}.jpg"))
            .collect();
        assert_eq!(left.len(), 1000);
        assert_eq!(left, wanted);
    }

    fn age(folder: &Path) {
        let long_ago = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::open(folder)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
    }

    #[test]
    fn a_deep_check_reads_again_every_folder_whose_change_time_moved_and_no_other() {
        let home = Home::new("pruned");
        home.file("Code/old/a.rs");
        home.file("Code/new/b.rs");
        home.file("Code/quiet/Deeper/c.rs");
        let mut names = Names::build(home.path());
        home.file("Code/old/unseen.rs");
        home.file("Code/new/seen.rs");
        age(&home.0.join("Code/old"));
        forget_listed();
        names.refresh(&home.0.join("Code"), true);
        let mut both = found(&names, "seen.rs");
        both.sort();
        assert_eq!(both, ["Code/new/seen.rs", "Code/old/unseen.rs"]);
        assert_eq!(
            listed_inside(&home.0.join("Code/quiet")),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn a_folder_moved_out_changed_and_moved_back_is_read_again_with_its_parent() {
        let home = Home::new("out-and-back");
        home.file("A/Quick/d1/old.txt");
        home.file("A/Quick/d2/Deeper/deep-old.txt");
        home.file("A/Quick/still/Deeper/untouched.txt");
        let away = home.0.with_extension("away");
        let mut names = Names::build(home.path());
        let quick = home.0.join("A/Quick");
        fs::rename(&quick, &away).unwrap();
        fs::File::create(away.join("d1/shallow-added.txt")).unwrap();
        fs::File::create(away.join("d2/Deeper/deep-added.txt")).unwrap();
        fs::create_dir(away.join("Brand new")).unwrap();
        fs::remove_file(away.join("d1/old.txt")).unwrap();
        fs::rename(&away, &quick).unwrap();
        forget_listed();
        names.refresh(&home.0.join("A"), false);
        assert_eq!(
            found(&names, "shallow-added"),
            ["A/Quick/d1/shallow-added.txt"]
        );
        assert_eq!(
            found(&names, "deep-added"),
            ["A/Quick/d2/Deeper/deep-added.txt"]
        );
        assert_eq!(found(&names, "brand new"), ["A/Quick/Brand new"]);
        assert_eq!(found(&names, "old.txt"), ["A/Quick/d2/Deeper/deep-old.txt"]);
        assert_eq!(
            listed_inside(&quick.join("still")),
            Vec::<PathBuf>::new(),
            "an unchanged folder inside was read again"
        );
    }

    struct MovedAwayWhileListed<'a> {
        names: &'a Names,
        folder: PathBuf,
        away: PathBuf,
    }

    impl Look for MovedAwayWhileListed<'_> {
        fn look<T>(&self, at: impl FnOnce(&Names) -> T) -> Option<T> {
            Some(at(self.names))
        }

        fn listing(&self, folder: &Path) {
            if folder == self.folder {
                fs::rename(&self.folder, &self.away).unwrap();
            }
        }
    }

    #[test]
    fn a_folder_that_vanished_while_it_was_read_is_read_again_with_its_parent() {
        let home = Home::new("vanished");
        home.file("A/Quick/kept.txt");
        let quick = home.0.join("A/Quick");
        let away = home.0.with_extension("away");
        let mut names = Names::build(home.path());
        home.file("A/Quick/added.txt");
        let moving = MovedAwayWhileListed {
            names: &names,
            folder: quick.clone(),
            away: away.clone(),
        };
        let changes = Names::changes_in(&moving, &quick, false);
        fs::rename(&away, &quick).unwrap();
        names.apply(changes);
        assert!(found(&names, "kept").is_empty());
        names.refresh(&home.0.join("A"), false);
        assert_eq!(found(&names, "kept"), ["A/Quick/kept.txt"]);
        assert_eq!(found(&names, "added"), ["A/Quick/added.txt"]);
    }

    #[test]
    fn a_folder_locked_since_it_was_read_is_noticed_by_a_deep_check() {
        let home = Home::new("locked-later");
        home.file("Code/pgdata/base/x");
        let pgdata = home.0.join("Code/pgdata");
        age(&pgdata);
        let mut names = Names::build(home.path());
        set_mode(&pgdata, 0o000);
        names.refresh(&home.0.join("Code"), true);
        let readable = names.readable(&pgdata);
        set_mode(&pgdata, 0o755);
        assert_eq!(readable, Some(false));
        assert_eq!(names.blocked(), [pgdata.to_str().unwrap()]);
    }

    #[test]
    fn a_folder_swapped_in_under_the_same_name_is_read_whole() {
        let home = Home::new("swapped");
        home.file("Project/build/stale.o");
        home.file("Project/build.new/fresh.o");
        let mut names = Names::build(home.path());
        let project = home.0.join("Project");
        fs::rename(project.join("build"), project.join("build.old")).unwrap();
        fs::rename(project.join("build.new"), project.join("build")).unwrap();
        fs::remove_dir_all(project.join("build.old")).unwrap();
        names.refresh(&project, false);
        assert!(found(&names, "stale").is_empty());
        assert_eq!(found(&names, "fresh"), ["Project/build/fresh.o"]);
    }

    #[test]
    fn a_folder_opened_up_after_being_blocked_is_read_whole() {
        let home = Home::new("opened-up");
        let documents = home.folder("Documents");
        set_mode(&documents, 0o000);
        let mut names = Names::build(home.path());
        set_mode(&documents, 0o755);
        home.file("Documents/Taxes/2026/return.pdf");
        names.refresh(&documents, false);
        assert!(names.blocked().is_empty());
        assert_eq!(found(&names, "return"), ["Documents/Taxes/2026/return.pdf"]);
    }

    #[test]
    fn only_a_missing_folder_counts_as_empty() {
        assert!(gone(&io::Error::from(io::ErrorKind::NotFound)));
        assert!(gone(&io::Error::from(io::ErrorKind::NotADirectory)));
        for passing in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::Interrupted,
            io::ErrorKind::OutOfMemory,
            io::ErrorKind::Other,
        ] {
            assert!(!gone(&io::Error::from(passing)), "{passing:?}");
        }
        assert!(
            listing(Path::new("/no/such/folder"), false, 0).is_some_and(|listed| listed.is_empty())
        );
    }

    #[test]
    fn refreshing_says_whether_anything_changed() {
        let home = Home::new("changed");
        home.file("Docs/a.txt");
        let mut names = Names::build(home.path());
        assert!(!names.refresh(&home.0.join("Docs"), false));
        home.file("Docs/b.txt");
        assert!(names.refresh(&home.0.join("Docs"), false));
        fs::remove_file(home.0.join("Docs/a.txt")).unwrap();
        assert!(names.refresh(&home.0.join("Docs"), false));
    }

    #[test]
    fn a_link_to_a_folder_is_listed_but_neither_followed_nor_called_a_file() {
        let home = Home::new("links");
        home.file("Real/inside.txt");
        std::os::unix::fs::symlink(home.0.join("Real"), home.0.join("Shortcut")).unwrap();
        let names = Names::build(home.path());
        let hits = names.search("shortcut", 10, &[]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].shape, files::Shape::Other);
        assert_eq!(found(&names, "inside"), ["Real/inside.txt"]);
    }

    struct Mounted(PathBuf);

    impl Drop for Mounted {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.0)
                .output();
        }
    }

    fn mount_volume(at: &Path, image: &Path) -> Option<Mounted> {
        let made = std::process::Command::new("/usr/bin/hdiutil")
            .args([
                "create",
                "-size",
                "4m",
                "-fs",
                "HFS+",
                "-volname",
                "RaidenTest",
            ])
            .arg(image)
            .output()
            .ok()?;
        fs::create_dir_all(at).ok()?;
        let attached = std::process::Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(at)
            .arg(image.with_extension("dmg"))
            .output()
            .ok()?;
        (made.status.success() && attached.status.success()).then(|| Mounted(at.to_owned()))
    }

    #[test]
    fn a_volume_mounted_inside_home_is_listed_but_never_read() {
        let home = Home::new("mounted");
        let scratch = std::env::temp_dir().join(format!("raiden-volume-{}", std::process::id()));
        let Some(volume) = mount_volume(&home.0.join("Shares/team"), &scratch) else {
            eprintln!("hdiutil could not mount a test volume here, so this check cannot run.");
            return;
        };
        fs::write(volume.0.join("remote-report.txt"), "").unwrap();
        home.file("Shares/local-note.txt");
        let mut names = Names::build(home.path());
        assert_eq!(found(&names, "team"), ["Shares/team"]);
        assert!(found(&names, "remote-report").is_empty());
        assert_eq!(names.blocked(), [volume.0.to_string_lossy()]);
        names.refresh(&volume.0, true);
        assert!(found(&names, "remote-report").is_empty());
        assert_eq!(found(&names, "local-note"), ["Shares/local-note.txt"]);
        drop(volume);
        let _ = fs::remove_file(scratch.with_extension("dmg"));
    }

    #[test]
    fn a_volume_mounted_over_a_known_folder_is_not_read_and_its_old_names_go() {
        let home = Home::new("mounted-over");
        home.file("Shares/team/old-local.txt");
        let mut names = Names::build(home.path());
        let team = home.0.join("Shares/team");
        fs::remove_file(team.join("old-local.txt")).unwrap();
        let scratch = std::env::temp_dir().join(format!("raiden-over-{}", std::process::id()));
        let Some(volume) = mount_volume(&team, &scratch) else {
            eprintln!("hdiutil could not mount a test volume here, so this check cannot run.");
            return;
        };
        fs::write(volume.0.join("remote.txt"), "").unwrap();
        names.refresh(&team, false);
        assert!(found(&names, "remote").is_empty());
        assert!(found(&names, "old-local").is_empty());
        assert_eq!(found(&names, "team"), ["Shares/team"]);
        drop(volume);
        let _ = fs::remove_file(scratch.with_extension("dmg"));
    }

    #[test]
    fn a_folder_replaced_by_a_link_is_not_followed() {
        let home = Home::new("replaced-by-link");
        home.file("Work/kept.txt");
        home.file("Elsewhere/secret.txt");
        let mut names = Names::build(home.path());
        fs::remove_dir_all(home.0.join("Work")).unwrap();
        std::os::unix::fs::symlink(home.0.join("Elsewhere"), home.0.join("Work")).unwrap();
        names.refresh(&home.0.join("Work"), false);
        assert!(found(&names, "kept").is_empty());
        assert_eq!(found(&names, "secret"), ["Elsewhere/secret.txt"]);
        let work = names.search("work", 10, &[]);
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].shape, files::Shape::Other);
    }

    #[test]
    fn installed_python_packages_are_not_read() {
        let home = Home::new("python-packages");
        home.file("app/.venv/lib/python3.12/site-packages/requests/api.py");
        home.file("app/venv/lib/python3.12/site-packages/numpy/core.py");
        home.file("usr/lib/python3/dist-packages/apt/cache.py");
        home.file("app/src/api_client.py");
        let names = Names::build(home.path());
        assert!(found(&names, "core.py").is_empty());
        assert!(found(&names, "cache.py").is_empty());
        assert_eq!(found(&names, "api_client"), ["app/src/api_client.py"]);
    }

    #[test]
    fn folders_spotlight_is_told_to_skip_are_not_read() {
        let home = Home::new("never-index");
        home.file("Taxes.noindex/2026-return.pdf");
        home.file("Private/.metadata_never_index");
        home.file("Private/medical.pdf");
        home.file("Code/visible.rs");
        let names = Names::build(home.path());
        assert!(found(&names, "2026-return").is_empty());
        assert!(found(&names, "medical").is_empty());
        assert_eq!(found(&names, "visible"), ["Code/visible.rs"]);
    }

    #[test]
    fn a_folder_comes_back_whole_after_the_volume_over_it_is_unmounted() {
        let home = Home::new("unmounted");
        home.file("Shares/team/old-local.txt");
        let mut names = Names::build(home.path());
        let team = home.0.join("Shares/team");
        let scratch = std::env::temp_dir().join(format!("raiden-unmount-{}", std::process::id()));
        let Some(volume) = mount_volume(&team, &scratch) else {
            eprintln!("hdiutil could not mount a test volume here, so this check cannot run.");
            return;
        };
        names.refresh(&team, false);
        assert!(found(&names, "old-local").is_empty());
        drop(volume);
        let _ = fs::remove_file(scratch.with_extension("dmg"));
        names.refresh(&team, false);
        assert_eq!(found(&names, "old-local"), ["Shares/team/old-local.txt"]);
    }

    #[test]
    fn a_change_below_a_folder_replaced_by_a_link_is_never_read_through_it() {
        let home = Home::new("link-ancestor");
        home.file("Work/sub/mine.txt");
        home.file("Elsewhere/sub/theirs.txt");
        let mut names = Names::build(home.path());
        fs::remove_dir_all(home.0.join("Work")).unwrap();
        std::os::unix::fs::symlink(home.0.join("Elsewhere"), home.0.join("Work")).unwrap();
        names.refresh(&home.0.join("Work/sub"), false);
        assert_eq!(found(&names, "theirs"), ["Elsewhere/sub/theirs.txt"]);
        assert!(found(&names, "mine").is_empty());
    }

    #[test]
    fn an_event_path_in_another_case_still_finds_its_folder() {
        let home = Home::new("case");
        home.file("Code/old.rs");
        let mut names = Names::build(home.path());
        home.file("Code/Deep/new.rs");
        names.refresh(&home.0.join("code/deep"), false);
        assert_eq!(found(&names, "new.rs"), ["Code/Deep/new.rs"]);
    }

    #[test]
    fn hits_inside_left_out_folders_never_crowd_out_the_rest() {
        let home = Home::new("left-out");
        for at in 0..20 {
            home.file(&format!("Documents/report {at}.txt"));
        }
        home.file("Code/deep/er/still/report.txt");
        let names = Names::build(home.path());
        let documents = home.0.join("Documents").to_str().unwrap().to_owned();
        let hits = names.search("report", 5, std::slice::from_ref(&documents));
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("Code/deep/er/still/report.txt"));
        assert_eq!(names.search("report", 5, &[]).len(), 5);
    }

    fn listed_inside(folder: &Path) -> Vec<PathBuf> {
        LISTED.with(|listed| {
            listed
                .borrow()
                .iter()
                .filter(|path| path.starts_with(folder))
                .cloned()
                .collect()
        })
    }

    fn forget_listed() {
        LISTED.with(|listed| listed.borrow_mut().clear());
    }

    #[test]
    fn a_withheld_folder_is_never_listed_whatever_asks_for_it() {
        let home = Home::new("withheld");
        home.file("Documents/Taxes/secret-return.pdf");
        home.file("Code/notes.txt");
        let documents = home.0.join("Documents");
        forget_listed();
        let mut names = Names::build_withholding(home.path(), std::slice::from_ref(&documents));
        home.file("Documents/Taxes/new-secret.pdf");
        names.refresh(&documents.join("Taxes"), false);
        names.refresh(&documents.join("Taxes/new-secret.pdf"), false);
        names.refresh(&documents, true);
        names.recheck(&documents);
        names.refresh(&home.0, true);
        names.recheck(&home.0);
        assert_eq!(names.folders_in(&home.0), [home.0.join("Code")]);
        fs::remove_dir_all(&documents).unwrap();
        home.file("Documents/Taxes/after-a-swap.pdf");
        names.refresh(&home.0, false);
        names.refresh(&home.0, true);
        assert_eq!(listed_inside(&documents), Vec::<PathBuf>::new());
        assert!(found(&names, "secret").is_empty());
        assert!(found(&names, "after-a-swap").is_empty());
        assert_eq!(found(&names, "notes"), ["Code/notes.txt"]);
        assert_eq!(names.blocked(), [documents.to_str().unwrap()]);
    }

    #[test]
    fn a_withheld_folder_renamed_in_another_case_is_still_withheld() {
        let home = Home::new("withheld-case");
        home.file("Documents/Taxes/secret-return.pdf");
        home.file("Code/notes.txt");
        let documents = home.0.join("Documents");
        let renamed = home.0.join("documents");
        let mut names = Names::build_withholding(home.path(), std::slice::from_ref(&documents));
        fs::rename(&documents, &renamed).unwrap();
        forget_listed();
        names.refresh(&home.0, false);
        names.refresh(&renamed.join("Taxes"), false);
        names.refresh(&home.0, true);
        names.withhold(&documents);
        assert_eq!(listed_inside(&renamed), Vec::<PathBuf>::new());
        assert_eq!(listed_inside(&documents), Vec::<PathBuf>::new());
        assert!(found(&names, "secret").is_empty());
        assert_eq!(found(&names, "notes"), ["Code/notes.txt"]);
        assert_eq!(names.withheld(), std::slice::from_ref(&documents));
        assert_eq!(names.withheld_as_listed(), std::slice::from_ref(&renamed));
        assert_eq!(names.readable(&renamed), None);
        names.allow(&renamed);
        assert!(names.withheld().is_empty());
        names.refresh(&renamed, false);
        assert_eq!(
            found(&names, "secret"),
            ["documents/Taxes/secret-return.pdf"]
        );
    }

    #[test]
    fn a_withheld_icloud_drive_is_never_listed() {
        let home = Home::new("withheld-drive");
        home.file("Library/Mobile Documents/com~apple~CloudDocs/Work/plan.key");
        let drive = PathBuf::from(files::icloud_drive(home.path()));
        forget_listed();
        let mut names = Names::build_withholding(home.path(), std::slice::from_ref(&drive));
        names.refresh(&drive, true);
        names.refresh(&drive.join("Work"), false);
        assert_eq!(listed_inside(&drive), Vec::<PathBuf>::new());
        assert!(found(&names, "plan").is_empty());
        assert_eq!(names.blocked(), [drive.to_str().unwrap()]);
    }

    #[test]
    fn allowing_a_withheld_folder_reads_it_whole_on_its_next_refresh() {
        let home = Home::new("allowed");
        home.file("Downloads/Invoices/invoice-2026.pdf");
        let downloads = home.0.join("Downloads");
        let mut names = Names::build_withholding(home.path(), std::slice::from_ref(&downloads));
        assert!(found(&names, "invoice").is_empty());
        names.allow(&downloads);
        assert!(names.withheld().is_empty());
        names.refresh(&downloads, false);
        assert_eq!(
            found(&names, "invoice"),
            ["Downloads/Invoices", "Downloads/Invoices/invoice-2026.pdf"]
        );
        assert!(names.blocked().is_empty());
    }

    #[test]
    fn withholding_a_folder_already_read_forgets_what_was_inside() {
        let home = Home::new("withhold-later");
        home.file("Desktop/Q3 totals.numbers");
        let desktop = home.0.join("Desktop");
        let mut names = Names::build(home.path());
        assert_eq!(found(&names, "totals"), ["Desktop/Q3 totals.numbers"]);
        names.withhold(&desktop);
        forget_listed();
        names.refresh(&desktop, true);
        names.refresh(&home.0, true);
        assert_eq!(listed_inside(&desktop), Vec::<PathBuf>::new());
        assert!(found(&names, "totals").is_empty());
        assert_eq!(names.blocked(), [desktop.to_str().unwrap()]);
    }

    #[test]
    fn a_folder_withheld_before_it_exists_is_withheld_once_it_appears() {
        let home = Home::new("withheld-later");
        home.file("Code/a.txt");
        let desktop = home.0.join("Desktop");
        let mut names = Names::build_withholding(home.path(), std::slice::from_ref(&desktop));
        home.file("Desktop/new-on-desktop.txt");
        forget_listed();
        names.refresh(&home.0, false);
        assert_eq!(listed_inside(&desktop), Vec::<PathBuf>::new());
        assert!(found(&names, "new-on-desktop").is_empty());
        assert_eq!(names.blocked(), [desktop.to_str().unwrap()]);
    }

    #[test]
    fn withheld_folders_stay_withheld_after_a_round_trip_to_disk() {
        let home = Home::new("withheld-saved");
        home.file("Documents/secret.txt");
        let documents = home.0.join("Documents");
        let names = Names::build_withholding(home.path(), std::slice::from_ref(&documents));
        let mut saved = Vec::new();
        names.write(&Stamp::default(), &mut saved).unwrap();
        let (mut loaded, _) = Names::read(saved.as_slice()).unwrap();
        assert_eq!(loaded.withheld(), std::slice::from_ref(&documents));
        forget_listed();
        loaded.refresh(&documents, true);
        assert_eq!(listed_inside(&documents), Vec::<PathBuf>::new());
        assert!(found(&loaded, "secret").is_empty());
    }

    #[test]
    fn a_folder_can_be_marked_blocked_by_its_watcher() {
        let home = Home::new("mark-blocked");
        let documents = home.folder("Documents");
        let mut names = Names::build(home.path());
        names.block(&documents);
        names.block(&home.0.join("Documents/not-there"));
        assert_eq!(names.blocked(), [documents.to_str().unwrap()]);
    }

    #[test]
    fn a_folder_lists_only_the_folders_inside_it_that_are_read() {
        let home = Home::new("folders-in");
        home.file("Code/app/src/main.rs");
        home.file("Code/app/node_modules/x/index.js");
        home.file("Code/notes.md");
        let names = Names::build(home.path());
        let mut inside = names.folders_in(&home.0.join("Code/app"));
        inside.sort();
        assert_eq!(inside, [home.0.join("Code/app/src")]);
        assert_eq!(names.folders_in(&home.0), [home.0.join("Code")]);
        assert!(names.folders_in(&home.0.join("Code/notes.md")).is_empty());
        assert!(names.folders_in(&home.0.join("Elsewhere")).is_empty());
    }

    #[test]
    fn something_new_at_the_top_of_home_counts_as_a_change() {
        let home = Home::new("top-level");
        let mut names = Names::build(home.path());
        home.file("new-at-home.txt");
        assert!(names.refresh(&home.0, false));
        assert_eq!(found(&names, "new-at-home"), ["new-at-home.txt"]);
    }

    #[test]
    fn a_query_of_only_accent_marks_finds_nothing() {
        let home = Home::new("marks");
        home.file("abc");
        assert!(
            Names::build(home.path())
                .search("\u{301}", 10, &[])
                .is_empty()
        );
    }

    #[test]
    fn a_word_never_matches_across_two_names() {
        let home = Home::new("across");
        home.file("abc");
        home.file("def");
        let names = Names::build(home.path());
        assert!(found(&names, "cd").is_empty());
        assert!(found(&names, "c/d").is_empty());
    }

    #[test]
    fn noise_hidden_files_and_package_insides_are_not_indexed() {
        let home = Home::new("noise");
        for noise in [
            ".config/needle.md",
            "Library/Caches/needle.md",
            "Applications/needle.app/x",
            "Code/web/node_modules/needle.js",
            "Code/rust/target/needle.d",
            "Downloads/Needle.app/Contents/Info.plist",
        ] {
            home.file(noise);
        }
        home.file("Code/needle.rs");
        let names = Names::build(home.path());
        let mut needles = found(&names, "needle");
        needles.sort();
        assert_eq!(needles, ["Code/needle.rs", "Downloads/Needle.app"]);
    }

    #[test]
    fn icloud_drive_is_indexed_even_though_library_is_not() {
        let home = Home::new("icloud");
        home.file("Library/Mobile Documents/com~apple~CloudDocs/Work/plan.key");
        home.file("Library/Mobile Documents/com~apple~Pages/plan.pages");
        let names = Names::build(home.path());
        assert_eq!(
            found(&names, "plan"),
            ["Library/Mobile Documents/com~apple~CloudDocs/Work/plan.key"]
        );
    }

    #[test]
    fn exact_names_come_before_longer_ones_then_shallow_before_deep() {
        let home = Home::new("rank");
        home.file("a/b/c/notes");
        home.file("my notes.md");
        home.file("notes");
        home.file("x/notes");
        let names = Names::build(home.path());
        assert_eq!(
            found(&names, "notes"),
            ["notes", "x/notes", "a/b/c/notes", "my notes.md"]
        );
    }

    #[test]
    fn only_the_best_are_kept_when_too_many_match() {
        let home = Home::new("most");
        for at in 0..50 {
            home.file(&format!("deep/er/report {at}.txt"));
        }
        home.file("report");
        let names = Names::build(home.path());
        let hits = names.search("report", 5, &[]);
        assert_eq!(hits.len(), 5);
        assert!(hits[0].path.ends_with("/report"));
        assert_eq!(hits[0].shape, files::Shape::File);
    }

    #[test]
    fn a_new_file_is_found_after_its_folder_is_refreshed() {
        let home = Home::new("added");
        let folder = home.folder("Documents");
        let mut names = Names::build(home.path());
        home.file("Documents/minutes.txt");
        assert!(found(&names, "minutes").is_empty());
        names.refresh(&folder, false);
        assert_eq!(found(&names, "minutes"), ["Documents/minutes.txt"]);
    }

    #[test]
    fn a_new_folder_is_read_whole() {
        let home = Home::new("new-folder");
        let mut names = Names::build(home.path());
        home.file("Projects/raiden/src/main.rs");
        names.refresh(&home.0.join("Projects/raiden/src"), false);
        assert_eq!(found(&names, "main.rs"), ["Projects/raiden/src/main.rs"]);
        assert_eq!(found(&names, "raiden"), ["Projects/raiden"]);
    }

    #[test]
    fn a_deleted_folder_takes_everything_inside_with_it() {
        let home = Home::new("deleted");
        home.file("Old/a/one.txt");
        home.file("Old/b/two.txt");
        let mut names = Names::build(home.path());
        fs::remove_dir_all(home.0.join("Old")).unwrap();
        names.refresh(&home.0.join("Old"), false);
        assert!(found(&names, "one").is_empty());
        assert!(found(&names, "two").is_empty());
        assert!(found(&names, "old").is_empty());
    }

    #[test]
    fn a_rename_shows_the_new_name_only() {
        let home = Home::new("renamed");
        home.file("Docs/draft.txt");
        let mut names = Names::build(home.path());
        fs::rename(home.0.join("Docs/draft.txt"), home.0.join("Docs/final.txt")).unwrap();
        names.refresh(&home.0.join("Docs"), false);
        assert!(found(&names, "draft").is_empty());
        assert_eq!(found(&names, "final"), ["Docs/final.txt"]);
    }

    #[test]
    fn a_deep_refresh_catches_changes_below_the_folder() {
        let home = Home::new("deep");
        home.file("Code/app/src/old.rs");
        let mut names = Names::build(home.path());
        fs::remove_file(home.0.join("Code/app/src/old.rs")).unwrap();
        home.file("Code/app/src/new.rs");
        names.refresh(&home.0.join("Code"), false);
        assert_eq!(found(&names, "old.rs"), ["Code/app/src/old.rs"]);
        names.refresh(&home.0.join("Code"), true);
        assert!(found(&names, "old.rs").is_empty());
        assert_eq!(found(&names, "new.rs"), ["Code/app/src/new.rs"]);
    }

    #[test]
    fn a_file_that_becomes_a_folder_is_replaced() {
        let home = Home::new("kind");
        home.file("thing");
        let mut names = Names::build(home.path());
        fs::remove_file(home.0.join("thing")).unwrap();
        home.file("thing/inside.txt");
        names.refresh(&home.0, false);
        let hits = names.search("thing", 10, &[]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].shape, files::Shape::Folder);
        assert_eq!(found(&names, "inside"), ["thing/inside.txt"]);
    }

    #[test]
    fn refreshing_outside_home_or_inside_noise_changes_nothing() {
        let home = Home::new("outside");
        home.file("Code/web/node_modules/pkg/index.js");
        let mut names = Names::build(home.path());
        let before = names.len();
        names.refresh(Path::new("/private/var"), true);
        names.refresh(&home.0.join("Code/web/node_modules/pkg"), true);
        assert_eq!(names.len(), before);
        assert!(found(&names, "index").is_empty());
    }

    #[test]
    fn changes_in_hidden_folders_and_library_never_relist_home() {
        let home = Home::new("hidden");
        home.file(".cache/old");
        let mut names = Names::build(home.path());
        home.file("unseen.txt");
        home.file(".cache/new/blob");
        home.file("Library/Caches/blob");
        names.refresh(&home.0.join(".cache/new"), false);
        names.refresh(&home.0.join("Library/Caches"), true);
        assert!(found(&names, "unseen").is_empty());
    }

    #[test]
    fn many_deletions_compact_the_index_without_losing_anything() {
        let home = Home::new("compact");
        for at in 0..40 {
            home.file(&format!("Temp/file {at}.txt"));
        }
        home.file("Keep/kept.txt");
        let mut names = Names::build(home.path());
        fs::remove_dir_all(home.0.join("Temp")).unwrap();
        names.refresh(&home.0, false);
        assert_eq!(names.dead, 0);
        assert_eq!(found(&names, "kept"), ["Keep/kept.txt"]);
        assert!(found(&names, "file").is_empty());
    }

    fn whole(names: &Names) -> bool {
        (0..offset(names.parent.len()))
            .filter(|id| names.alive(*id))
            .all(|id| {
                let parent = names.parent[id as usize];
                parent == NONE || names.alive(parent)
            })
    }

    #[test]
    fn a_big_change_carried_out_in_small_steps_keeps_the_tree_whole_at_every_step() {
        let home = Home::new("steps");
        for at in 0..60 {
            home.file(&format!("Big/old {at}/inside.txt"));
        }
        let mut names = Names::build(home.path());
        for at in 0..30 {
            fs::remove_dir_all(home.0.join(format!("Big/old {at}"))).unwrap();
        }
        for at in 0..60 {
            home.file(&format!("Big/new {at}/inside.txt"));
        }
        let mut plan = Plan::from(names.changes(&home.0.join("Big"), false));
        let mut steps = 0;
        while names.prepare(&mut plan) {
            names.carry_out(&mut plan, 7);
            steps += 1;
            assert!(
                whole(&names),
                "step {steps} left a name inside a removed folder"
            );
        }
        assert!(steps > 10, "{steps} steps");
        assert!(plan.changed());
        assert_eq!(found(&names, "old").len(), 30);
        assert_eq!(found(&names, "new").len(), 60);
        assert_eq!(found(&names, "inside").len(), 90);
        assert!(names.drift(&Names::build(home.path())).is_clear());
    }

    #[test]
    fn changes_read_before_a_compaction_are_never_applied_to_the_renumbered_index() {
        let home = Home::new("stale-changes");
        for at in 0..40 {
            home.file(&format!("Temp/file {at}.txt"));
        }
        home.file("Notes/Sub/old.md");
        let mut names = Names::build(home.path());
        let notes = home.0.join("Notes/Sub");
        home.file("Notes/Sub/new.md");
        let stale = names.changes(&notes, false);
        fs::remove_dir_all(home.0.join("Temp")).unwrap();
        names.refresh(&home.0, false);
        assert_eq!(names.dead, 0, "the refresh did not compact");
        assert!(!names.apply(stale));
        assert!(found(&names, "new.md").is_empty());
        assert_eq!(found(&names, "old.md"), ["Notes/Sub/old.md"]);
        names.refresh(&notes, false);
        assert_eq!(found(&names, "new.md"), ["Notes/Sub/new.md"]);
    }

    fn blocked_by_scan(names: &Names) -> Vec<String> {
        (0..offset(names.parent.len()))
            .filter(|id| names.alive(*id) && names.blocked_at(*id))
            .map(|id| names.path(id))
            .collect()
    }

    fn examined_by(names: &Names) -> usize {
        EXAMINED.with(|examined| examined.set(0));
        let _ = names.blocked();
        EXAMINED.with(std::cell::Cell::get)
    }

    #[test]
    fn blocked_folders_are_kept_as_they_change_and_never_found_by_walking_every_name() {
        let home = Home::new("blocked-kept");
        for at in 0..40 {
            home.file(&format!("Temp/file {at}.txt"));
        }
        home.file("Code/private/secret.txt");
        home.file("Documents/plan.txt");
        home.file("Desktop/shot.png");
        let mut names = Names::build(home.path());
        let private = home.0.join("Code/private");
        let documents = home.0.join("Documents");
        let desktop = home.0.join("Desktop");
        let check = |names: &Names, wanted: usize| {
            assert_eq!(examined_by(names), wanted);
            assert_eq!(names.blocked(), blocked_by_scan(names));
            assert_eq!(names.blocked().len(), wanted);
            assert_eq!(
                examined_by(names),
                0,
                "the paths were built again unchanged"
            );
        };
        check(&names, 0);
        set_mode(&private, 0o000);
        names.refresh(&private, false);
        set_mode(&private, 0o755);
        check(&names, 1);
        names.withhold(&documents);
        names.block(&desktop);
        check(&names, 3);
        fs::remove_dir_all(home.0.join("Code")).unwrap();
        fs::remove_dir_all(home.0.join("Temp")).unwrap();
        names.refresh(&home.0, false);
        assert_eq!(names.dead, 0, "the refresh did not compact");
        check(&names, 2);
        names.refresh(&desktop, false);
        check(&names, 1);
        names.allow(&documents);
        names.refresh(&documents, false);
        check(&names, 0);
        names.withhold(&documents);
        let mut saved = Vec::new();
        names.write(&Stamp::default(), &mut saved).unwrap();
        let (loaded, _) = Names::read(saved.as_slice()).unwrap();
        check(&loaded, 1);
        assert_eq!(found_readable(&loaded, "plan"), Vec::<String>::new());
    }

    fn found_readable(names: &Names, query: &str) -> Vec<String> {
        names
            .search_readable(query, 10, &[])
            .into_iter()
            .map(|hit| hit.path)
            .collect()
    }

    #[test]
    fn a_readable_search_leaves_out_blocked_folders_and_the_folders_it_is_given() {
        let home = Home::new("readable");
        home.file("Code/private/secret-notes.txt");
        home.file("Documents/notes.txt");
        home.file("Kept/notes.md");
        let mut names = Names::build(home.path());
        names.block(&home.0.join("Code/private"));
        let documents = home.0.join("Documents");
        let hits = names.search_readable("notes", 10, std::slice::from_ref(&documents));
        let paths: Vec<&str> = hits.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, [home.0.join("Kept/notes.md").to_str().unwrap()]);
    }

    #[test]
    fn the_index_survives_a_round_trip_to_disk() {
        let home = Home::new("round-trip");
        home.file("Code/lantern/AGENTS.md");
        home.file("Library/Mobile Documents/com~apple~CloudDocs/plan.key");
        home.file("Gone/x.txt");
        let mut names = Names::build(home.path());
        fs::remove_dir_all(home.0.join("Gone")).unwrap();
        names.refresh(&home.0, false);
        let stamp = Stamp {
            home: 123_456_789,
            drive: 123_000_000,
            history: "6F9C2A1E".to_owned(),
        };
        let mut saved = Vec::new();
        names.write(&stamp, &mut saved).unwrap();
        let (loaded, read_stamp) = Names::read(saved.as_slice()).unwrap();
        assert_eq!(read_stamp, stamp);
        assert_eq!(loaded.home(), home.path());
        assert_eq!(loaded.len(), names.len());
        assert_eq!(found(&loaded, "agents"), ["Code/lantern/AGENTS.md"]);
        assert_eq!(found(&loaded, "plan").len(), 1);
        assert!(found(&loaded, "x.txt").is_empty());
        let mut loaded = loaded;
        home.file("Code/added.txt");
        loaded.refresh(&home.0.join("Code"), false);
        assert_eq!(found(&loaded, "added"), ["Code/added.txt"]);
    }

    #[test]
    fn a_folder_is_not_read_again_while_its_change_time_stays_the_same() {
        let home = Home::new("same-date");
        home.file("Docs/log.txt");
        let docs = home.0.join("Docs");
        let mut names = Names::build(home.path());
        fs::write(docs.join("log.txt"), "more").unwrap();
        assert!(names.changes(&docs, false).0.is_empty());
        home.file("Docs/added.txt");
        assert_eq!(names.changes(&docs, false).0.len(), 1);
        names.refresh(&docs, false);
        assert_eq!(found(&names, "added"), ["Docs/added.txt"]);
        assert!(names.changes(&docs, false).0.is_empty());
    }

    #[test]
    fn the_dates_folders_were_read_at_are_saved_with_the_index() {
        let home = Home::new("saved-dates");
        home.file("Docs/log.txt");
        let docs = home.0.join("Docs");
        let mut saved = Vec::new();
        Names::build(home.path())
            .write(&Stamp::default(), &mut saved)
            .unwrap();
        let (loaded, _) = Names::read(saved.as_slice()).unwrap();
        fs::write(docs.join("log.txt"), "more").unwrap();
        assert!(loaded.changes(&docs, false).0.is_empty());
    }

    #[test]
    fn a_recheck_or_a_deep_check_reads_a_folder_whatever_its_date() {
        let home = Home::new("whatever-date");
        let docs = home.folder("Docs");
        let mut names = Names::build(home.path());
        let mut deep = Names::build(home.path());
        home.file("Docs/unseen.txt");
        for index in [&mut names, &mut deep] {
            index.note_changed(index.locate(&docs), changed_now(&docs));
            index.refresh(&docs, false);
            assert!(found(index, "unseen").is_empty());
        }
        names.recheck(&docs);
        deep.refresh(&docs, true);
        assert_eq!(found(&names, "unseen"), ["Docs/unseen.txt"]);
        assert_eq!(found(&deep, "unseen"), ["Docs/unseen.txt"]);
    }

    #[test]
    fn an_index_saved_by_an_older_version_is_refused() {
        let home = Home::new("older");
        home.file("a.txt");
        let mut saved = Vec::new();
        Names::build(home.path())
            .write(&Stamp::default(), &mut saved)
            .unwrap();
        saved[8..12].copy_from_slice(&6_u32.to_le_bytes());
        assert!(Names::read(saved.as_slice()).is_err());
    }

    #[test]
    fn a_damaged_index_is_refused_rather_than_misread() {
        let home = Home::new("damaged");
        home.file("a.txt");
        let mut saved = Vec::new();
        Names::build(home.path())
            .write(&Stamp::default(), &mut saved)
            .unwrap();
        assert!(Names::read(&saved[..saved.len() - 1]).is_err());
        assert!(Names::read(&b"NOTRAIDEN"[..]).is_err());
        let mut wrong_version = saved.clone();
        wrong_version[8] = 9;
        assert!(Names::read(wrong_version.as_slice()).is_err());
        let mut longer = saved.clone();
        longer.push(0);
        assert!(Names::read(longer.as_slice()).is_err());
    }

    #[test]
    fn a_saved_index_with_one_damaged_name_is_refused() {
        let home = Home::new("bit-rot");
        home.file("Archive/original-report.txt");
        let mut saved = Vec::new();
        Names::build(home.path())
            .write(&Stamp::default(), &mut saved)
            .unwrap();
        assert!(Names::read(saved.as_slice()).is_ok());
        let at = saved
            .windows(b"original".len())
            .position(|window| window == b"original")
            .unwrap();
        saved[at] = b'0';
        assert!(Names::read(saved.as_slice()).is_err());
    }

    fn invented(count: usize) -> Names {
        const STARTS: [&str; 16] = [
            "b", "d", "f", "k", "l", "m", "n", "p", "r", "s", "t", "v", "z", "ch", "st", "gr",
        ];
        const VOWELS: [&str; 4] = ["a", "e", "i", "o"];
        const ENDINGS: [&str; 8] = [".md", ".rs", ".pdf", ".jpg", ".txt", ".swift", ".json", ""];
        let mut seed: u64 = 7;
        let mut next = move |below: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % below
        };
        let mut names = Names::new("/Users/someone");
        let mut folders = std::collections::VecDeque::from([0]);
        while names.parent.len() < count
            && let Some(folder) = folders.pop_front()
        {
            for at in 0..24 {
                let word: String = (0..2 + next(3))
                    .map(|_| format!("{}{}", STARTS[next(16)], VOWELS[next(4)]))
                    .collect();
                if at < 4 {
                    let inode = u64::try_from(names.parent.len()).unwrap();
                    folders.push_back(names.push(folder, Kind::Folder, &word, inode));
                } else {
                    let name = format!("{word}-{}{}", next(1000), ENDINGS[next(8)]);
                    names.push(folder, Kind::File, &name, 0);
                }
            }
        }
        names.shrink();
        names
    }

    #[test]
    fn keeping_only_the_best_gives_the_top_of_the_full_list() {
        let names = invented(20_000);
        for query in ["ste", "ra", "ko md", "chi ra", "ra ste", "la ra"] {
            let all = names.search(query, 0, &[]);
            assert!(all.len() > 14, "{query}");
            assert_eq!(names.search(query, 7, &[]), all[..7], "{query}");
        }
    }

    #[test]
    #[ignore = "builds a million invented names; run in release with --ignored --nocapture"]
    fn searching_a_million_names_takes_well_under_a_frame() {
        let names = invented(1_000_000);
        eprintln!(
            "{} names, {:.1} MB in memory",
            names.len(),
            names.bytes() as f64 / 1e6
        );
        let mut slowest = std::time::Duration::ZERO;
        for query in [
            "ste",
            "mira",
            "kova md",
            "tegra pdf",
            "chi mira",
            "kova lime",
            "zzzqqq",
        ] {
            let mut best = std::time::Duration::MAX;
            let mut count = 0;
            for _ in 0..20 {
                let started = std::time::Instant::now();
                count = names.search(query, 5000, &[]).len();
                best = best.min(started.elapsed());
            }
            eprintln!("{query:>10}: {count:>5} hits in {best:?}");
            slowest = slowest.max(best);
        }
        assert!(slowest < std::time::Duration::from_millis(8), "{slowest:?}");
    }

    #[test]
    #[ignore = "reads the whole home folder; run with --ignored --nocapture to measure"]
    fn measures_the_real_home_folder() {
        let home = std::env::var("HOME").unwrap();
        let started = std::time::Instant::now();
        let names = Names::build(&home);
        let built = started.elapsed();
        let mut saved = Vec::new();
        names.write(&Stamp::default(), &mut saved).unwrap();
        let started = std::time::Instant::now();
        let (loaded, _) = Names::read(saved.as_slice()).unwrap();
        let read = started.elapsed();
        eprintln!(
            "{} entries, built in {built:?}, {:.1} MB in memory, {:.1} MB on disk, read back in {read:?}",
            names.len(),
            names.bytes() as f64 / 1e6,
            saved.len() as f64 / 1e6,
        );
        for query in ["e", "ent", "agents", "readme md", "canción", "zzzqqq"] {
            let started = std::time::Instant::now();
            let hits = loaded.search(query, 5000, &[]);
            eprintln!(
                "{query:>10}: {:>6} hits in {:?}",
                hits.len(),
                started.elapsed()
            );
        }
    }

    #[test]
    fn drift_lists_what_the_live_index_lacks_and_what_it_holds_in_excess() {
        let home = Home::new("drift");
        home.file("Notes/kept.txt");
        home.file("Notes/gone.txt");
        let live = Names::build(home.path());
        fs::remove_file(home.0.join("Notes/gone.txt")).unwrap();
        home.file("Notes/new.txt");
        let fresh = Names::build(home.path());
        let found = live.drift(&fresh);
        let path = |name: &str| format!("{}/Notes/{name}", home.path());
        assert_eq!(found.missing, [path("new.txt")]);
        assert_eq!(found.extra, [path("gone.txt")]);
        assert_eq!(found.entries, 3);
        assert!(fresh.drift(&fresh).is_clear());
    }

    #[test]
    fn a_second_look_ignores_names_inside_a_folder_that_cannot_be_read() {
        let home = Home::new("second-look-locked");
        home.file("Locked/inside.txt");
        let locked = home.0.join("Locked");
        let mut names = Names::build(home.path());
        set_mode(&locked, 0o000);
        names.refresh(&locked, false);
        let inside = format!("{}/inside.txt", locked.display());
        let confirmed = Drift {
            missing: vec![format!("{}/unseen.txt", locked.display())],
            extra: vec![inside],
            entries: 2,
            cleared: 0,
        }
        .confirmed(&names);
        set_mode(&locked, 0o755);
        assert_eq!(names.blocked(), [locked.to_str().unwrap()]);
        assert!(confirmed.is_clear(), "{confirmed:?}");
    }

    #[test]
    fn a_second_look_clears_differences_the_disk_no_longer_shows() {
        let home = Home::new("second-look");
        home.file("Notes/brief.txt");
        let live = Names::build(home.path());
        let path = |name: &str| format!("{}/Notes/{name}", home.path());
        let doubted = Drift {
            missing: vec![path("brief.txt"), path("never-there.txt")],
            extra: vec![path("brief.txt"), path("ghost.txt")],
            entries: 2,
            cleared: 0,
        };
        let confirmed = doubted.confirmed(&live);
        assert!(confirmed.is_clear(), "{confirmed:?}");
        assert_eq!(confirmed.cleared, 4);
        fs::remove_file(home.0.join("Notes/brief.txt")).unwrap();
        let stale = Drift {
            extra: vec![path("brief.txt")],
            ..Drift::default()
        }
        .confirmed(&live);
        assert_eq!(stale.extra, [path("brief.txt")]);
    }
}
