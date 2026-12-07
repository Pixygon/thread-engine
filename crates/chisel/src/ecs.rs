//! The things of an endless world: every tree, stone, hut and person as an entity, kept by the cell it
//! stands in.
//!
//! An endless world cannot hold its things in one list. It streams: the cells near the person are made, the
//! ones left behind are dropped. So the things are stored the way the land is ([`crate::world`]):
//!
//! - A [`Cell`] is one square of the world. It holds a [`Table`] for each kind of thing in it, and a table
//!   holds its things as **columns**: one array for every place, one for every size. A system that turns,
//!   culls or moves things walks an array, not a list of objects.
//! - A cell is **generated** from the land's seed whenever it is needed, the same every time. So a thing's
//!   [`Id`] is where it was made: its cell, its kind and its number in that cell's order. The tree by the
//!   stream is the same tree after the cell was dropped and made again.
//! - What a person or an agent **changes** (a tree felled, a stone moved, a hut put down) is a short list
//!   per cell ([`Changes`]), laid over the cell each time it is made. That list is all that needs keeping:
//!   it is how an endless generated world is also one that can be edited and remembers.
//!
//! Columns are named, not fixed: a block that brings a new component brings a new column, at run time, with
//! no change here. The names every thing has are in [`col`].

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// A cell's place in the world's grid.
pub type CellKey = (i32, i32);

/// The columns every placed thing has.
pub mod col {
    /// Where it stands: `[x, y, z]`.
    pub const PLACE: &str = "place";
    /// How it is turned: `[yaw in degrees, lean about x, lean about z]`.
    pub const TURN: &str = "turn";
    /// How big it is.
    pub const SIZE: &str = "size";
    /// Its colour over the asset's own.
    pub const TINT: &str = "tint";
}

/// Rows a change added get numbers from here up, so they never meet a generated row's number.
pub const ADDED: u32 = 1 << 31;

/// One thing: the cell it was made in, its kind, and its number in that cell's order.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id {
    pub cell: CellKey,
    pub kind: String,
    pub row: u32,
}

/// One column of a table: a value for every thing in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Column {
    Num(Vec<f32>),
    Vec3(Vec<[f32; 3]>),
    Text(Vec<String>),
}

/// One value of a column, as a change or a new thing carries it.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell1 {
    Num(f32),
    Vec3([f32; 3]),
    Text(String),
}

impl Cell1 {
    fn to_json(&self) -> Value {
        match self {
            Cell1::Num(n) => json!(n),
            Cell1::Vec3(v) => json!(v),
            Cell1::Text(t) => json!(t),
        }
    }

    fn from_json(v: &Value) -> Option<Cell1> {
        match v {
            Value::Number(n) => Some(Cell1::Num(n.as_f64()? as f32)),
            Value::String(t) => Some(Cell1::Text(t.clone())),
            Value::Array(a) if a.len() == 3 => Some(Cell1::Vec3([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32])),
            _ => None,
        }
    }
}

impl Column {
    fn len(&self) -> usize {
        match self {
            Column::Num(v) => v.len(),
            Column::Vec3(v) => v.len(),
            Column::Text(v) => v.len(),
        }
    }

    fn swap_remove(&mut self, at: usize) {
        match self {
            Column::Num(v) => drop(v.swap_remove(at)),
            Column::Vec3(v) => drop(v.swap_remove(at)),
            Column::Text(v) => drop(v.swap_remove(at)),
        }
    }

    /// Put a value at `at`, or one past the end. A value of another type than the column's is not taken.
    fn set(&mut self, at: usize, value: &Cell1) -> bool {
        fn put<T: Clone>(v: &mut Vec<T>, at: usize, x: &T) -> bool {
            if at < v.len() {
                v[at] = x.clone();
            } else {
                v.push(x.clone());
            }
            true
        }
        match (self, value) {
            (Column::Num(v), Cell1::Num(x)) => put(v, at, x),
            (Column::Vec3(v), Cell1::Vec3(x)) => put(v, at, x),
            (Column::Text(v), Cell1::Text(x)) => put(v, at, x),
            _ => false,
        }
    }

    fn empty_like(value: &Cell1) -> Column {
        match value {
            Cell1::Num(_) => Column::Num(Vec::new()),
            Cell1::Vec3(_) => Column::Vec3(Vec::new()),
            Cell1::Text(_) => Column::Text(Vec::new()),
        }
    }

    /// The value a thing has when nothing was said: nothing, in the column's own type.
    fn blank(&self) -> Cell1 {
        match self {
            Column::Num(_) => Cell1::Num(0.0),
            Column::Vec3(_) => Cell1::Vec3([0.0; 3]),
            Column::Text(_) => Cell1::Text(String::new()),
        }
    }
}

/// Every thing of one kind in one cell, as columns of equal length.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Table {
    /// What kind of thing: the asset drawn for it.
    pub kind: String,
    /// Each thing's number: its [`Id::row`]. Generated things count from 0 in the order they were made.
    pub rows: Vec<u32>,
    columns: BTreeMap<String, Column>,
}

impl Table {
    pub fn new(kind: &str) -> Table {
        Table { kind: kind.to_string(), ..Default::default() }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Add a thing with these values; a column it does not name gets nothing. Its number is the next one.
    pub fn push(&mut self, values: &[(&str, Cell1)]) -> u32 {
        let row = self.rows.iter().filter(|r| **r < ADDED).max().map_or(0, |r| r + 1);
        self.push_as(row, values);
        row
    }

    fn push_as(&mut self, row: u32, values: &[(&str, Cell1)]) {
        let at = self.rows.len();
        for (name, value) in values {
            let column = self.columns.entry(name.to_string()).or_insert_with(|| Column::empty_like(value));
            // A column that began after other things were made is filled up to here first.
            while column.len() < at {
                let blank = column.blank();
                column.set(usize::MAX, &blank);
            }
            column.set(at, value);
        }
        self.rows.push(row);
        for column in self.columns.values_mut() {
            if column.len() < self.rows.len() {
                let blank = column.blank();
                column.set(usize::MAX, &blank);
            }
        }
    }

    fn at(&self, row: u32) -> Option<usize> {
        self.rows.iter().position(|r| *r == row)
    }

    fn remove(&mut self, row: u32) -> bool {
        let Some(at) = self.at(row) else { return false };
        self.rows.swap_remove(at);
        self.columns.values_mut().for_each(|c| c.swap_remove(at));
        true
    }

    fn set(&mut self, row: u32, column: &str, value: &Cell1) -> bool {
        let (Some(at), len) = (self.at(row), self.rows.len()) else { return false };
        let col = self.columns.entry(column.to_string()).or_insert_with(|| {
            let mut made = Column::empty_like(value);
            let blank = made.blank();
            (0..len).for_each(|_| drop(made.set(usize::MAX, &blank)));
            made
        });
        col.set(at, value)
    }

    /// A column of numbers, one for each thing. Empty when the table has no such column.
    pub fn nums(&self, column: &str) -> &[f32] {
        match self.columns.get(column) {
            Some(Column::Num(v)) => v,
            _ => &[],
        }
    }

    /// A column of threes (a place, a turn, a colour).
    pub fn vec3s(&self, column: &str) -> &[[f32; 3]] {
        match self.columns.get(column) {
            Some(Column::Vec3(v)) => v,
            _ => &[],
        }
    }

    pub fn texts(&self, column: &str) -> &[String] {
        match self.columns.get(column) {
            Some(Column::Text(v)) => v,
            _ => &[],
        }
    }

    /// A column to change in place: what a system that moves things walks.
    pub fn vec3s_mut(&mut self, column: &str) -> &mut [[f32; 3]] {
        match self.columns.get_mut(column) {
            Some(Column::Vec3(v)) => v,
            _ => &mut [],
        }
    }

    pub fn nums_mut(&mut self, column: &str) -> &mut [f32] {
        match self.columns.get_mut(column) {
            Some(Column::Num(v)) => v,
            _ => &mut [],
        }
    }
}

/// One square of the world and the things in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub key: CellKey,
    pub tables: Vec<Table>,
    /// Counts up whenever the cell's things change: what draws them knows to look again.
    pub version: u32,
}

impl Cell {
    pub fn new(key: CellKey) -> Cell {
        Cell { key, tables: Vec::new(), version: 0 }
    }

    /// The table for a kind of thing, made if the cell has none yet.
    pub fn table(&mut self, kind: &str) -> &mut Table {
        let at = self.tables.iter().position(|t| t.kind == kind).unwrap_or_else(|| {
            self.tables.push(Table::new(kind));
            self.tables.len() - 1
        });
        &mut self.tables[at]
    }

    pub fn things(&self) -> usize {
        self.tables.iter().map(Table::len).sum()
    }

    fn apply(&mut self, change: &Change) -> bool {
        let did = match change {
            Change::Remove { kind, row } => self.tables.iter_mut().find(|t| t.kind == *kind).is_some_and(|t| t.remove(*row)),
            Change::Set { kind, row, column, value } => self.tables.iter_mut().find(|t| t.kind == *kind).is_some_and(|t| t.set(*row, column, value)),
            Change::Add { kind, row, values } => {
                let table = self.table(kind);
                if table.at(*row).is_some() {
                    false
                } else {
                    let values: Vec<(&str, Cell1)> = values.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                    table.push_as(*row, &values);
                    true
                }
            }
        };
        self.version += u32::from(did);
        did
    }
}

/// One thing a person or an agent changed in a cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A thing is gone: a tree felled, a stone carried off.
    Remove { kind: String, row: u32 },
    /// One value of a thing is another: it was moved, turned, grown, painted.
    Set { kind: String, row: u32, column: String, value: Cell1 },
    /// A thing that the land did not make: a hut, a planted tree.
    Add { kind: String, row: u32, values: Vec<(String, Cell1)> },
}

impl Change {
    fn to_json(&self) -> Value {
        match self {
            Change::Remove { kind, row } => json!({ "remove": kind, "row": row }),
            Change::Set { kind, row, column, value } => json!({ "set": kind, "row": row, "column": column, "value": value.to_json() }),
            Change::Add { kind, row, values } => json!({ "add": kind, "row": row, "values": values.iter().map(|(k, v)| (k.clone(), v.to_json())).collect::<BTreeMap<_, _>>() }),
        }
    }

    fn from_json(v: &Value) -> Option<Change> {
        let row = v["row"].as_u64()? as u32;
        if let Some(kind) = v["remove"].as_str() {
            return Some(Change::Remove { kind: kind.to_string(), row });
        }
        if let Some(kind) = v["set"].as_str() {
            return Some(Change::Set { kind: kind.to_string(), row, column: v["column"].as_str()?.to_string(), value: Cell1::from_json(&v["value"])? });
        }
        let kind = v["add"].as_str()?.to_string();
        let values = v["values"].as_object()?.iter().filter_map(|(k, v)| Some((k.clone(), Cell1::from_json(v)?))).collect();
        Some(Change::Add { kind, row, values })
    }
}

/// Everything that was changed in a world, by cell: the only part of its things that must be kept.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Changes {
    by_cell: BTreeMap<CellKey, Vec<Change>>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.by_cell.is_empty()
    }

    pub fn of(&self, key: CellKey) -> &[Change] {
        self.by_cell.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Note a change. One that undoes or replaces an earlier one takes its place, so the list stays as
    /// short as what is different.
    fn note(&mut self, key: CellKey, change: Change) {
        let list = self.by_cell.entry(key).or_default();
        match &change {
            Change::Remove { kind, row } => {
                let before = list.len();
                list.retain(|c| !matches!(c, Change::Set { kind: k, row: r, .. } | Change::Add { kind: k, row: r, .. } if k == kind && r == row));
                // Removing a thing that a change added leaves nothing to say about it at all.
                if *row >= ADDED && before != list.len() {
                    if list.is_empty() {
                        self.by_cell.remove(&key);
                    }
                    return;
                }
            }
            Change::Set { kind, row, column, value } => {
                // A value set on a thing a change added goes into that addition.
                if let Some(Change::Add { values, .. }) = list.iter_mut().find(|c| matches!(c, Change::Add { kind: k, row: r, .. } if k == kind && r == row)) {
                    values.retain(|(name, _)| name != column);
                    values.push((column.clone(), value.clone()));
                    return;
                }
                list.retain(|c| !matches!(c, Change::Set { kind: k, row: r, column: n, .. } if k == kind && r == row && n == column));
            }
            Change::Add { .. } => {}
        }
        list.push(change);
    }

    /// The changes as text, to keep beside the world.
    pub fn to_json(&self) -> String {
        Value::Array(self.by_cell.iter().map(|(key, list)| json!({ "cell": [key.0, key.1], "changes": list.iter().map(Change::to_json).collect::<Vec<_>>() })).collect()).to_string()
    }

    /// Changes from the text [`Changes::to_json`] gave. A change that cannot be read is left out.
    pub fn from_json(text: &str) -> Changes {
        let mut changes = Changes::default();
        let cells: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
        for cell in &cells {
            let (Some(x), Some(z)) = (cell["cell"][0].as_i64(), cell["cell"][1].as_i64()) else { continue };
            let list: Vec<Change> = cell["changes"].as_array().into_iter().flatten().filter_map(Change::from_json).collect();
            if !list.is_empty() {
                changes.by_cell.insert((x as i32, z as i32), list);
            }
        }
        changes
    }
}

/// The things of a world: the cells that are loaded now, and everything that was ever changed.
#[derive(Default)]
pub struct Store {
    cells: HashMap<CellKey, Cell>,
    pub changes: Changes,
}

impl Store {
    pub fn with(changes: Changes) -> Store {
        Store { cells: HashMap::new(), changes }
    }

    /// Take in a cell as the land generated it: what was changed there is laid over it.
    pub fn load(&mut self, mut cell: Cell) -> &Cell {
        for change in self.changes.of(cell.key).to_vec() {
            cell.apply(&change);
        }
        let key = cell.key;
        self.cells.insert(key, cell);
        &self.cells[&key]
    }

    /// Let a cell go. What was changed in it stays known.
    pub fn unload(&mut self, key: CellKey) {
        self.cells.remove(&key);
    }

    /// Let go of every cell the keeper does not want.
    pub fn retain(&mut self, mut keep: impl FnMut(CellKey) -> bool) {
        self.cells.retain(|key, _| keep(*key));
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    pub fn cell(&self, key: CellKey) -> Option<&Cell> {
        self.cells.get(&key)
    }

    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.cells.values()
    }

    /// Every loaded cell, to change in place: what a system walks.
    pub fn cells_mut(&mut self) -> impl Iterator<Item = &mut Cell> {
        self.cells.values_mut()
    }

    /// The thing nearest a point, within `reach`, among those whose kind the filter lets through: "that tree".
    pub fn nearest(&self, x: f32, z: f32, reach: f32, mut wanted: impl FnMut(&str) -> bool) -> Option<(Id, [f32; 3])> {
        let mut best: Option<(f32, Id, [f32; 3])> = None;
        for cell in self.cells.values() {
            for table in cell.tables.iter().filter(|t| wanted(&t.kind)) {
                for (at, place) in table.vec3s(col::PLACE).iter().enumerate() {
                    let away = (place[0] - x).hypot(place[2] - z);
                    if away <= reach && best.as_ref().is_none_or(|b| away < b.0) {
                        best = Some((away, Id { cell: cell.key, kind: table.kind.clone(), row: table.rows[at] }, *place));
                    }
                }
            }
        }
        best.map(|b| (b.1, b.2))
    }

    fn change(&mut self, key: CellKey, change: Change) -> bool {
        let Some(cell) = self.cells.get_mut(&key) else { return false };
        if !cell.apply(&change) {
            return false;
        }
        self.changes.note(key, change);
        true
    }

    /// Take a thing out of the world, for good. `false` when it is not there (or its cell is not loaded).
    pub fn remove(&mut self, id: &Id) -> bool {
        self.change(id.cell, Change::Remove { kind: id.kind.clone(), row: id.row })
    }

    /// Give one value of a thing another value, for good.
    pub fn set(&mut self, id: &Id, column: &str, value: Cell1) -> bool {
        self.change(id.cell, Change::Set { kind: id.kind.clone(), row: id.row, column: column.to_string(), value })
    }

    /// Put a new thing into a loaded cell, for good: its id, or nothing when the cell is not loaded.
    pub fn add(&mut self, key: CellKey, kind: &str, values: &[(&str, Cell1)]) -> Option<Id> {
        let taken = |row: u32| self.changes.of(key).iter().any(|c| matches!(c, Change::Add { kind: k, row: r, .. } if k == kind && *r == row));
        let row = (ADDED..).find(|row| !taken(*row))?;
        let values = values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        self.change(key, Change::Add { kind: kind.to_string(), row, values }).then(|| Id { cell: key, kind: kind.to_string(), row })
    }
}

/// What runs over the things each moment, in order: sight, level, wind, minds. A block that brings a new
/// behaviour adds a system here.
#[derive(Default)]
pub struct Systems {
    list: Vec<(String, Box<dyn FnMut(&mut Store, f32) + Send>)>,
}

impl Systems {
    /// Add a system after those already there. One of the same name is replaced where it stands.
    pub fn add(&mut self, name: &str, system: impl FnMut(&mut Store, f32) + Send + 'static) {
        match self.list.iter_mut().find(|s| s.0 == name) {
            Some(slot) => slot.1 = Box::new(system),
            None => self.list.push((name.to_string(), Box::new(system))),
        }
    }

    pub fn names(&self) -> Vec<&str> {
        self.list.iter().map(|s| s.0.as_str()).collect()
    }

    /// Run every system once, in order, for a moment `dt` seconds long.
    pub fn run(&mut self, store: &mut Store, dt: f32) {
        for (_, system) in &mut self.list {
            system(store, dt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell as a land would generate it: the same every time, from its place alone.
    fn generated(key: CellKey) -> Cell {
        let mut cell = Cell::new(key);
        for i in 0..5 {
            let at = [key.0 as f32 * 10.0 + i as f32, 0.0, key.1 as f32 * 10.0];
            cell.table("tree").push(&[(col::PLACE, Cell1::Vec3(at)), (col::SIZE, Cell1::Num(1.0 + i as f32 * 0.1)), (col::TINT, Cell1::Vec3([1.0; 3]))]);
        }
        cell.table("stone").push(&[(col::PLACE, Cell1::Vec3([key.0 as f32 * 10.0 + 7.0, 0.0, 3.0])), (col::SIZE, Cell1::Num(0.4))]);
        cell
    }

    #[test]
    fn a_table_keeps_its_things_as_columns_of_equal_length() {
        let cell = generated((0, 0));
        let trees = &cell.tables[0];
        assert_eq!((trees.len(), trees.vec3s(col::PLACE).len(), trees.nums(col::SIZE).len(), trees.vec3s(col::TINT).len()), (5, 5, 5, 5));
        assert_eq!(trees.rows, [0, 1, 2, 3, 4]);
        assert_eq!(trees.nums(col::SIZE)[3], 1.3);
        assert!(trees.nums("no such column").is_empty() && trees.texts(col::SIZE).is_empty());
        // A new component is a new column, for the things that have it and nothing for the rest.
        let mut cell = cell;
        let stones = cell.table("stone");
        stones.push(&[(col::PLACE, Cell1::Vec3([1.0, 0.0, 1.0])), ("carved", Cell1::Text("a rune".into()))]);
        assert_eq!(stones.texts("carved"), ["", "a rune"]);
        assert_eq!(stones.nums(col::SIZE), [0.4, 0.0]);
        assert_eq!(cell.things(), 7);
    }

    #[test]
    fn what_is_changed_is_still_changed_when_the_cell_is_made_again() {
        let mut store = Store::default();
        store.load(generated((2, 0)));
        // "That tree": the one nearest the point.
        let (tree, at) = store.nearest(22.2, 0.1, 3.0, |kind| kind == "tree").unwrap();
        assert_eq!((tree.row, at), (2, [22.0, 0.0, 0.0]));
        assert!(store.nearest(22.2, 0.1, 3.0, |kind| kind == "hut").is_none());
        assert!(store.nearest(500.0, 0.0, 3.0, |_| true).is_none());

        // Fell it, move the stone, and put down a hut.
        assert!(store.remove(&tree));
        assert!(!store.remove(&tree), "it is felled once");
        let (stone, _) = store.nearest(27.0, 3.0, 1.0, |kind| kind == "stone").unwrap();
        assert!(store.set(&stone, col::PLACE, Cell1::Vec3([25.0, 0.0, 5.0])));
        let hut = store.add((2, 0), "hut", &[(col::PLACE, Cell1::Vec3([23.0, 0.0, 4.0])), (col::SIZE, Cell1::Num(2.0))]).unwrap();
        assert!(hut.row >= ADDED);
        assert!(store.add((9, 9), "hut", &[]).is_none(), "nothing is put where no land is loaded");
        let seen = store.cell((2, 0)).unwrap().clone();
        assert_eq!(seen.things(), 6);

        // The person walks away and comes back: the cell is dropped, made again by the land, and is as it was left.
        store.unload((2, 0));
        assert!(store.cell((2, 0)).is_none());
        let back = store.load(generated((2, 0))).clone();
        assert_eq!(back.tables, seen.tables);
        assert_eq!(back.tables[0].rows.len(), 4);
        assert!(!back.tables[0].rows.contains(&2), "the felled tree does not grow back");
        // The other trees are the same trees: the same numbers at the same places.
        let trees = &back.tables[0];
        let third = trees.rows.iter().position(|r| *r == 3).unwrap();
        assert_eq!(trees.vec3s(col::PLACE)[third], [23.0, 0.0, 0.0]);

        // After a restart only the changes were kept, and they are enough.
        let kept = store.changes.to_json();
        let mut again = Store::with(Changes::from_json(&kept));
        assert_eq!(again.changes, store.changes);
        assert_eq!(again.load(generated((2, 0))).tables, seen.tables);
        // A cell nobody touched is as the land makes it.
        assert_eq!(again.load(generated((3, 0))).tables, generated((3, 0)).tables);
    }

    #[test]
    fn the_kept_list_is_as_short_as_what_is_different() {
        let mut store = Store::default();
        store.load(generated((0, 0)));
        let (stone, _) = store.nearest(7.0, 3.0, 1.0, |kind| kind == "stone").unwrap();
        for step in 0..50 {
            store.set(&stone, col::PLACE, Cell1::Vec3([step as f32, 0.0, 0.0]));
        }
        assert_eq!(store.changes.of((0, 0)).len(), 1, "fifty moves of one stone are one line");
        // A hut put down, repainted and taken away again leaves nothing.
        let hut = store.add((0, 0), "hut", &[(col::PLACE, Cell1::Vec3([1.0, 0.0, 1.0]))]).unwrap();
        store.set(&hut, col::TINT, Cell1::Vec3([1.0, 0.5, 0.5]));
        assert_eq!(store.changes.of((0, 0)).len(), 2);
        store.remove(&hut);
        assert_eq!(store.changes.of((0, 0)).len(), 1);
        // A moved stone that is then carried off is one removal.
        store.remove(&stone);
        assert_eq!(store.changes.of((0, 0)), [Change::Remove { kind: "stone".into(), row: 0 }]);
        // Two huts get two numbers, also after a restart.
        let a = store.add((0, 0), "hut", &[]).unwrap();
        let mut again = Store::with(Changes::from_json(&store.changes.to_json()));
        again.load(generated((0, 0)));
        let b = again.add((0, 0), "hut", &[]).unwrap();
        assert_ne!(a.row, b.row);
        assert_eq!(Changes::from_json("not json"), Changes::default());
    }

    #[test]
    fn systems_run_in_order_over_columns() {
        let mut store = Store::default();
        store.load(generated((0, 0)));
        store.load(generated((1, 0)));
        let mut systems = Systems::default();
        // Wind: every tree leans a little further each moment.
        systems.add("wind", |store, dt| {
            for cell in store.cells_mut() {
                for table in cell.tables.iter_mut().filter(|t| t.kind == "tree") {
                    table.nums_mut(col::SIZE).iter_mut().for_each(|s| *s += dt);
                }
            }
        });
        systems.add("count", |store, _| assert_eq!(store.cells().map(Cell::things).sum::<usize>(), 12));
        systems.add("wind", |store, dt| {
            for cell in store.cells_mut() {
                cell.table("tree").nums_mut(col::SIZE).iter_mut().for_each(|s| *s += 2.0 * dt);
            }
        });
        assert_eq!(systems.names(), ["wind", "count"], "a system of the same name takes the old one's place");
        systems.run(&mut store, 0.5);
        assert_eq!(store.cell((0, 0)).unwrap().tables[0].nums(col::SIZE)[0], 2.0);
        // What a system does each moment is not a kept change.
        assert!(store.changes.is_empty());
    }
}
