//! Turn the user's description into the flat netlist that is laid out:
//! inline items become equipment next to one end of their line, and a port
//! used by several lines gets a main pipe with a tap (a generated tee) per
//! line.  Generated ids start with ``_``.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value;

use crate::elements::{AUTO_TEE_PORTS, Geometry};
use crate::error::{Error, Result};
use crate::netlist::{Connection, Equipment};
use crate::pyval::{self, Params};

pub const GENERATED_PREFIX: &str = "_";
pub const TAP_PREFIX: &str = "_T_";

/// Identifies a branching point whose orientation/arm assignment can be
/// chosen automatically.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BranchKey {
    /// User-declared tee with `arms: "auto"` or undirected ports (`in`/`out`/`p`).
    AutoTee(String),
    /// Shared port `(equipment_id, port_name)` expanded into auto-tee(s).
    SharedPort(String, String),
}

/// Concrete orientation and arm assignment for a branching point.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BranchChoice {
    /// A single tee whose lines (in canonical expansion order) attach to `arms`.
    /// For a shared port, `stem` is the arm connecting back to the owner's port;
    /// for a user auto-tee, `stem` is `None`.
    Single { stem: Option<char>, arms: Vec<char> },
    /// A multi-tap header running in `way` ("e", "w", "we", "n", or "s") with
    /// optional per-line branch arm overrides ('n'/'s' for H, 'e'/'w' for V).
    Header { way: String, tap_arms: Vec<Option<char>> },
}

/// One branching point discovered during expansion, along with the choice
/// currently applied and alternative choices worth evaluating.
#[derive(Clone, Debug)]
pub struct BranchSite {
    pub key: BranchKey,
    pub tee_ids: Vec<String>,
    pub chosen: BranchChoice,
    pub candidates: Vec<BranchChoice>,
}

/// A tee on the level of an element with a vertical (N/S) shared port.
#[derive(Clone, Debug)]
pub struct PendingTee {
    pub tee: String,
    pub owner: String,
    pub port: String,
    pub side: char,
    pub stack_offset: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Expanded {
    pub equipment: Vec<Equipment>,
    pub connections: Vec<Connection>,
    pub geos: HashMap<String, Arc<Geometry>>,
    pub pending: Vec<PendingTee>,
    pub headers: Vec<Vec<String>>,
    pub owners: IndexMap<String, String>,
    pub branches: Vec<BranchSite>,
}

/// Geometries by item id, built once.
pub struct Geos<'a> {
    build: &'a dyn Fn(&Equipment) -> Result<Arc<Geometry>>,
    cache: RefCell<HashMap<String, Arc<Geometry>>>,
}

impl<'a> Geos<'a> {
    pub fn new(build: &'a dyn Fn(&Equipment) -> Result<Arc<Geometry>>) -> Geos<'a> {
        Geos {
            build,
            cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn get(&self, e: &Equipment) -> Result<Arc<Geometry>> {
        if let Some(g) = self.cache.borrow().get(&e.id) {
            return Ok(g.clone());
        }
        let g = (self.build)(e)?;
        self.cache.borrow_mut().insert(e.id.clone(), g.clone());
        Ok(g)
    }

    pub fn invalidate(&self, id: &str) {
        self.cache.borrow_mut().remove(id);
    }
}

/// ``edges``: off-sheet flags that will stand on a sheet edge (``"left"`` /
/// ``"right"``, flow layout; ``"local"`` beside their item).
pub fn expand(
    equipment: &[Equipment],
    connections: &[Connection],
    build: &dyn Fn(&Equipment) -> Result<Arc<Geometry>>,
    edges: Option<&HashMap<String, String>>,
) -> Result<Expanded> {
    expand_with_choices(equipment, connections, build, edges, None)
}

pub fn expand_with_choices(
    equipment: &[Equipment],
    connections: &[Connection],
    build: &dyn Fn(&Equipment) -> Result<Arc<Geometry>>,
    edges: Option<&HashMap<String, String>>,
    choices: Option<&HashMap<BranchKey, BranchChoice>>,
) -> Result<Expanded> {
    let mut eqs: Vec<Equipment> = equipment.to_vec();
    let geos = Geos::new(build);
    let flat = inline(&mut eqs, connections, &geos)?;
    let mut pending = Vec::new();
    let mut headers = Vec::new();
    let mut owners = IndexMap::new();
    let mut branches = Vec::new();
    let empty_edges = HashMap::new();
    let empty_choices = HashMap::new();
    let edges = edges.unwrap_or(&empty_edges);
    let choices = choices.unwrap_or(&empty_choices);
    let flat = resolve_auto_tees(&mut eqs, flat, &geos, &mut headers, &mut branches, edges, choices)?;
    let flat = auto_tees(
        &mut eqs,
        flat,
        &geos,
        &mut pending,
        &mut headers,
        &mut owners,
        &mut branches,
        edges,
        choices,
    )?;
    let mut out_geos = HashMap::new();
    for e in &eqs {
        out_geos.insert(e.id.clone(), geos.get(e)?);
    }
    Ok(Expanded {
        equipment: eqs,
        connections: flat,
        geos: out_geos,
        pending,
        headers,
        owners,
        branches,
    })
}

// -- inline items ----------------------------------------------------------------
fn inline(eqs: &mut Vec<Equipment>, connections: &[Connection], geos: &Geos) -> Result<Vec<Connection>> {
    let mut by_id: HashMap<String, Equipment> = eqs.iter().map(|e| (e.id.clone(), e.clone())).collect();
    let mut results: Vec<Option<Vec<Connection>>> = connections
        .iter()
        .map(|c| {
            if c.inline.is_empty() {
                Some(vec![c.clone()])
            } else {
                None
            }
        })
        .collect();
    let mut todo: Vec<usize> = (0..connections.len()).filter(|&ci| results[ci].is_none()).collect();
    while !todo.is_empty() {
        let ready: Vec<usize> = todo
            .iter()
            .copied()
            .filter(|&ci| connections[ci].ends().iter().all(|(e, _)| by_id.contains_key(*e)))
            .collect();
        if ready.is_empty() {
            let c = &connections[todo[0]];
            let missing = c.ends().iter().find(|(e, _)| !by_id.contains_key(*e)).unwrap().0;
            return Err(Error::Key(format!(
                "{} -> {}: unknown equipment {}",
                c.src,
                c.dst,
                pyval::str_repr(missing)
            )));
        }
        for ci in ready {
            results[ci] = Some(expand_line(ci, &connections[ci], eqs, &mut by_id, geos)?);
            todo.retain(|&x| x != ci);
        }
    }
    Ok(results.into_iter().flatten().flatten().collect())
}

fn expand_line(
    ci: usize,
    c: &Connection,
    eqs: &mut Vec<Equipment>,
    by_id: &mut HashMap<String, Equipment>,
    geos: &Geos,
) -> Result<Vec<Connection>> {
    let order: HashMap<&str, usize> = eqs.iter().enumerate().map(|(i, e)| (e.id.as_str(), i)).collect();
    let [(s, _), (d, _)] = c.ends();
    let forward = order[s] <= order[d];
    let mut anchor = c.anchor.clone();
    let d_off = geos.get(&by_id[d])?.off_sheet;
    if anchor == "auto" {
        let off = d_off && !geos.get(&by_id[s])?.off_sheet;
        anchor = if off { "src" } else { "dst" }.into();
    }
    let a = by_id[if anchor == "dst" { d } else { s }].clone();
    let home = if d_off { by_id[d].clone() } else { a.clone() };

    let mut chain: Vec<Equipment> = Vec::new();
    for (k, item) in c.inline.iter().enumerate() {
        let mut params: Params = item.params.clone();
        if !forward && !params.contains_key("mirror") {
            params.insert("mirror".into(), Value::Bool(true));
        }
        let level = match item.level {
            None => home.tier(),
            Some(l) => l,
        };
        let id = item
            .id
            .clone()
            .unwrap_or_else(|| format!("{GENERATED_PREFIX}L{ci}_{k}"));
        let mut eq = Equipment::new(&id, &item.typ, Some(level), params);
        eq.desc = item.desc.clone();
        eq.elevation = item.elevation;
        if by_id.contains_key(&eq.id) {
            return Err(Error::Value(format!("duplicate id {}", pyval::str_repr(&eq.id))));
        }
        let ports = &geos.get(&eq)?.ports;
        for p in [&item.port_in, &item.port_out] {
            if !ports.contains_key(p) {
                let mut known: Vec<&String> = ports.keys().collect();
                known.sort();
                return Err(Error::Key(format!(
                    "inline {} ({}) has no port {}; known: {} (set 'in' / 'out')",
                    pyval::str_repr(&item.typ),
                    eq.id,
                    pyval::str_repr(p),
                    pyval::list_repr(&known)
                )));
            }
        }
        by_id.insert(eq.id.clone(), eq.clone());
        chain.push(eq);
    }

    let i = order[a.id.as_str()];
    let at = if (anchor == "dst") == forward { i } else { i + 1 };
    let mut ins = chain.clone();
    if !forward {
        ins.reverse();
    }
    eqs.splice(at..at, ins);
    let mut refs = vec![c.src.clone()];
    for (eq, item) in chain.iter().zip(&c.inline) {
        refs.push(format!("{}.{}", eq.id, item.port_in));
        refs.push(format!("{}.{}", eq.id, item.port_out));
    }
    refs.push(c.dst.clone());
    let last = refs.len() - 2;
    Ok((0..refs.len())
        .step_by(2)
        .map(|j| {
            let mut n = Connection::new(&refs[j], &refs[j + 1], &c.kind);
            n.recycle = c.recycle && j == last;
            n
        })
        .collect())
}

// -- shared ports -> main pipe (header) with taps ------------------------------------
type Use = (usize, usize); // (connection index, end: 0 = src, 1 = dst)

fn sign(v: i64) -> i64 {
    (v > 0) as i64 - (v < 0) as i64
}

/// What the main pipe of one shared port is worked out from.
struct Port<'a> {
    conns: &'a [Connection],
    by_id: &'a HashMap<String, Equipment>,
    order: HashMap<String, usize>,
    n_eqs: i64,
    edges: &'a HashMap<String, String>,
    geos: &'a Geos<'a>,
    owner_id: &'a str,
    level: i64,
    across: &'static str,
    pipe_h: Option<i64>,
}

impl Port<'_> {
    fn other(&self, u: Use) -> Option<&Equipment> {
        self.by_id.get(self.conns[u.0].end(1 - u.1).0)
    }

    fn other_port(&self, u: Use) -> &str {
        self.conns[u.0].end(1 - u.1).1
    }

    /// Where the line's other end lies in the order (+: right).
    fn rel(&self, u: Use) -> i64 {
        let Some(o) = self.other(u) else { return 0 };
        let edge = match self.edges.get(&o.id).map(String::as_str) {
            Some("left") => -1,
            Some("right") => 1,
            _ => 0,
        };
        let owner_flag = self.edges.get(self.owner_id).is_some_and(|s| !s.is_empty());
        if edge != 0 && !owner_flag {
            return edge * self.n_eqs;
        }
        self.order[&o.id] as i64 - self.order[self.owner_id] as i64
    }

    fn dy(&self, u: Use) -> i64 {
        match self.other(u) {
            None => 0,
            Some(o) => sign(o.tier() - self.level),
        }
    }

    /// The side the line's other port faces (``""`` if unknown).
    fn faces(&self, u: Use) -> Result<String> {
        let Some(o) = self.other(u) else {
            return Ok(String::new());
        };
        let g = self.geos.get(o)?;
        Ok(g.ports
            .get(self.other_port(u))
            .map(|p| p.side.to_string())
            .unwrap_or_default())
    }

    fn height(&self, e: &Equipment, side: &str, offset: i64) -> Result<i64> {
        let g = self.geos.get(e)?;
        let at = match side {
            "N" => g.height,
            "S" => 0,
            _ => offset,
        };
        Ok(e.elevation.unwrap_or(0) + at)
    }

    /// The tap's arm the line enters by (see the Python ``arm_of``).
    fn arm_of(&self, u: Use, way: &str, passes: bool) -> Result<String> {
        let dy = self.dy(u);
        if dy != 0 {
            return Ok(if dy > 0 { "n" } else { "s" }.into());
        }
        let f = self.faces(u)?;
        let Some(o) = self.other(u) else {
            return Ok(self.across.into());
        };
        if f != "N" && f != "S" {
            let facing = if way == "e" { "W" } else { "E" };
            let g = self.geos.get(o)?;
            if passes && f == facing && g.nozzles {
                if let Some(ph) = self.pipe_h {
                    if o.elevation.unwrap_or(0) + g.height >= ph {
                        return Ok("n".into());
                    }
                }
            }
            return Ok(self.across.into());
        }
        if let Some(ph) = self.pipe_h {
            let port = self.geos.get(o)?.ports[self.other_port(u)];
            let h = self.height(o, &f, port.offset)?;
            let beyond = if f == "N" { h < ph } else { h > ph };
            if beyond {
                return Ok(if f == "N" { "s" } else { "n" }.into());
            }
            return Ok(self.across.into());
        }
        Ok(if f == "N" { "s" } else { "n" }.into())
    }

    fn ahead(&self, u: Use, sign: i64) -> bool {
        sign * self.rel(u) > 0 && self.dy(u) == 0
    }

    fn level_run(&self, u: Use, sign: i64) -> Result<bool> {
        let f = self.faces(u)?;
        Ok(self.ahead(u, sign) && f != "N" && f != "S")
    }

    fn far_end(&self, u: Use) -> String {
        match self.other(u) {
            None => "None".into(),
            Some(o) => format!("{}|{}|{:?}|{:?}", o.typ, self.other_port(u), o.level, o.elevation),
        }
    }

    fn at_edge(&self, u: Use) -> bool {
        self.other(u)
            .is_some_and(|o| matches!(self.edges.get(&o.id).map(String::as_str), Some("left" | "right")))
    }
}

fn opposite_arm(side: char) -> char {
    match side.to_ascii_uppercase() {
        'N' => 's',
        'S' => 'n',
        'E' => 'w',
        _ => 'e',
    }
}

fn canonical_arms(arms: &[char]) -> String {
    let mut out = String::new();
    for c in ['w', 'e', 'n', 's'] {
        if arms.contains(&c) {
            out.push(c);
        }
    }
    if out.is_empty() {
        out.push_str("wen");
    }
    out
}

fn is_cardinal_port(port: &str) -> Option<char> {
    match port {
        "n" => Some('n'),
        "s" => Some('s'),
        "e" => Some('e'),
        "w" => Some('w'),
        _ => None,
    }
}

fn is_auto_tee_port(port: &str) -> bool {
    AUTO_TEE_PORTS.contains(&port)
}

/// True if `eq` is a `tee` whose orientation should be resolved automatically.
pub fn is_auto_tee(eq: &Equipment, conns: &[Connection]) -> bool {
    if eq.typ != "tee" {
        return false;
    }
    match eq.param("arms").and_then(Value::as_str) {
        Some(a) => a.eq_ignore_ascii_case("auto"),
        None => conns
            .iter()
            .any(|c| c.ends().iter().any(|&(e, p)| e == eq.id && is_auto_tee_port(p))),
    }
}

fn arm_affinity(arm: char, dy: i64, rel: i64, other_side: &str, is_incoming: bool) -> i64 {
    let mut s = 0i64;
    match arm {
        'n' => {
            if dy > 0 {
                s += 3;
            } else if dy < 0 {
                s -= 2;
            }
            if other_side == "S" {
                s += 1;
            }
        }
        's' => {
            if dy < 0 {
                s += 3;
            } else if dy > 0 {
                s -= 2;
            }
            if other_side == "N" {
                s += 1;
            }
        }
        'e' => {
            if rel > 0 {
                s += 3;
            } else if rel < 0 {
                s -= 2;
            }
            if other_side == "W" {
                s += 1;
            }
        }
        'w' => {
            if rel < 0 {
                s += 3;
            } else if rel > 0 {
                s -= 2;
            }
            if other_side == "E" {
                s += 1;
            }
        }
        _ => {}
    }
    if dy == 0 && rel == 0 {
        if (is_incoming && arm == 'w') || (!is_incoming && arm == 'e') {
            s += 1;
        }
    }
    s
}

/// Generate all distinct assignments of `m` lines (1..=4) to `{w, e, n, s}`
/// respecting optional pinned arms.
fn permute_arms(pins: &[Option<char>]) -> Vec<Vec<char>> {
    let all = ['w', 'e', 'n', 's'];
    let mut out = Vec::new();
    let mut cur = Vec::with_capacity(pins.len());
    fn rec(pins: &[Option<char>], all: &[char; 4], cur: &mut Vec<char>, out: &mut Vec<Vec<char>>) {
        let k = cur.len();
        if k == pins.len() {
            out.push(cur.clone());
            return;
        }
        if let Some(p) = pins[k] {
            if !cur.contains(&p) {
                cur.push(p);
                rec(pins, all, cur, out);
                cur.pop();
            }
            return;
        }
        for &c in all {
            if !cur.contains(&c) {
                cur.push(c);
                rec(pins, all, cur, out);
                cur.pop();
            }
        }
    }
    rec(pins, &all, &mut cur, &mut out);
    out
}

/// Resolve user-declared tees with `arms: "auto"` (or omitted arms using
/// `in`/`out`/`p` ports) into concrete cardinal arms.
#[allow(clippy::too_many_arguments)]
fn resolve_auto_tees(
    eqs: &mut Vec<Equipment>,
    mut conns: Vec<Connection>,
    geos: &Geos,
    headers: &mut Vec<Vec<String>>,
    branches: &mut Vec<BranchSite>,
    edges: &HashMap<String, String>,
    choices: &HashMap<BranchKey, BranchChoice>,
) -> Result<Vec<Connection>> {
    let auto_ids: Vec<String> = eqs
        .iter()
        .filter(|e| is_auto_tee(e, &conns))
        .map(|e| e.id.clone())
        .collect();
    if auto_ids.is_empty() {
        return Ok(conns);
    }

    let mut trunks: HashMap<usize, Vec<Connection>> = HashMap::new();
    for tee_id in auto_ids {
        let mut us: Vec<(Use, String)> = Vec::new();
        let mut has_unknown = false;
        for (ci, c) in conns.iter().enumerate() {
            for (end, (e, p)) in c.ends().iter().enumerate() {
                if *e == tee_id {
                    if !is_auto_tee_port(p) && is_cardinal_port(p).is_none() {
                        has_unknown = true;
                    }
                    us.push(((ci, end), p.to_string()));
                }
            }
        }
        if has_unknown {
            continue;
        }

        let order: HashMap<String, usize> = eqs.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
        let by_id: HashMap<String, Equipment> = eqs.iter().map(|e| (e.id.clone(), e.clone())).collect();
        let tee_eq = by_id[&tee_id].clone();
        let tee_idx = order[&tee_id];
        let key = BranchKey::AutoTee(tee_id.clone());

        if us.is_empty() {
            let e = &mut eqs[tee_idx];
            Arc::make_mut(&mut e.params).insert("arms".into(), Value::from("wen"));
            geos.invalidate(&tee_id);
            continue;
        }

        let pins: Vec<Option<char>> = us.iter().map(|(_, p)| is_cardinal_port(p)).collect();
        let dup_pin = {
            let mut seen: Vec<char> = Vec::new();
            let mut dup = false;
            for p in pins.iter().flatten() {
                if seen.contains(p) {
                    dup = true;
                    break;
                }
                seen.push(*p);
            }
            dup
        };

        if us.len() <= 4 && !dup_pin {
            let mut infos: Vec<(i64, i64, String, bool)> = Vec::with_capacity(us.len());
            for &((ci, end), _) in &us {
                let (other_id, other_port) = conns[ci].end(1 - end);
                let (dy, rel, other_side) = if let Some(o) = by_id.get(other_id) {
                    let dy = sign(o.tier() - tee_eq.tier());
                    let rel = match edges.get(&o.id).map(String::as_str) {
                        Some("left") => -(eqs.len() as i64),
                        Some("right") => eqs.len() as i64,
                        _ => order[&o.id] as i64 - tee_idx as i64,
                    };
                    let side = geos
                        .get(o)?
                        .ports
                        .get(other_port)
                        .map(|p| p.side.to_string())
                        .unwrap_or_default();
                    (dy, rel, side)
                } else {
                    (0, 0, String::new())
                };
                // end == 1 means `other -> tee` (incoming into tee)
                infos.push((dy, rel, other_side, end == 1));
            }

            let mut perms = permute_arms(&pins);
            perms.sort_by_cached_key(|arms| {
                let score: i64 = arms
                    .iter()
                    .zip(&infos)
                    .map(|(&a, (dy, rel, side, inc))| arm_affinity(a, *dy, *rel, side, *inc))
                    .sum();
                (-score, arms.clone())
            });
            let default_arms = perms
                .first()
                .cloned()
                .unwrap_or_else(|| vec!['w', 'e', 'n', 's'][..us.len()].to_vec());
            let chosen_arms = match choices.get(&key) {
                Some(BranchChoice::Single { stem: None, arms }) if arms.len() == us.len() && perms.contains(arms) => {
                    arms.clone()
                }
                _ => default_arms,
            };

            let arms_str = canonical_arms(&chosen_arms);
            {
                let e = &mut eqs[tee_idx];
                Arc::make_mut(&mut e.params).insert("arms".into(), Value::from(arms_str));
                geos.invalidate(&tee_id);
            }
            for (&((ci, end), _), &arm) in us.iter().zip(&chosen_arms) {
                let r = format!("{tee_id}.{arm}");
                conns[ci] = if end == 0 {
                    conns[ci].with_src(&r)
                } else {
                    conns[ci].with_dst(&r)
                };
            }
            let chosen = BranchChoice::Single {
                stem: None,
                arms: chosen_arms,
            };
            let candidates: Vec<BranchChoice> = perms
                .into_iter()
                .map(|arms| BranchChoice::Single { stem: None, arms })
                .filter(|c| *c != chosen)
                .collect();
            branches.push(BranchSite {
                key,
                tee_ids: vec![tee_id],
                chosen,
                candidates,
            });
            continue;
        }

        // >= 5 connections (or duplicate cardinal pins on an auto-tee):
        // expand into a multi-tap main pipe starting at `tee_id`.
        let stem_idx = {
            let ins: Vec<usize> = us
                .iter()
                .enumerate()
                .filter(|(_, ((_, end), p))| *end == 1 || p == "in")
                .map(|(k, _)| k)
                .collect();
            let outs: Vec<usize> = us
                .iter()
                .enumerate()
                .filter(|(_, ((_, end), p))| *end == 0 || p == "out")
                .map(|(k, _)| k)
                .collect();
            if ins.len() == 1 {
                ins[0]
            } else if outs.len() == 1 {
                outs[0]
            } else {
                0
            }
        };
        let stem_use = us[stem_idx].0;
        let rest: Vec<Use> = us
            .iter()
            .enumerate()
            .filter(|&(k, _)| k != stem_idx)
            .map(|(_, (u, _))| *u)
            .collect();
        let split = stem_use.1 == 1;
        let kind = conns[stem_use.0].kind.clone();
        let level = tee_eq.tier();
        let mut ids = vec![tee_id.clone()];
        for k in 2..rest.len() + 2 {
            ids.push(format!("{TAP_PREFIX}{tee_id}_{k}"));
        }
        let way = match choices.get(&key) {
            Some(BranchChoice::Header { way, .. }) if matches!(way.as_str(), "e" | "w" | "n" | "s") => way.clone(),
            _ => "e".to_string(),
        };
        let tap_overrides: HashMap<Use, char> = match choices.get(&key) {
            Some(BranchChoice::Header { tap_arms, .. }) if tap_arms.len() == rest.len() => rest
                .iter()
                .copied()
                .zip(tap_arms.iter().copied())
                .filter_map(|(u, a)| a.map(|c| (u, c)))
                .collect(),
            _ => HashMap::new(),
        };
        let p = Port {
            conns: &conns,
            by_id: &by_id,
            order,
            n_eqs: eqs.len() as i64,
            edges,
            geos,
            owner_id: &tee_id,
            level,
            across: "n",
            pipe_h: None,
        };
        let mut run = Run {
            p: &p,
            alike: false,
            split,
            kind,
            level,
            ids: ids.into_iter(),
            refs: HashMap::new(),
            pieces: Vec::new(),
        };
        let mut chain = if way == "n" || way == "s" {
            let (ch, _) = run.run_vertical("__STEM__", &way, &rest, &tap_overrides, false, 'N')?;
            ch
        } else {
            run.run("__STEM__", &way, &rest, &tap_overrides)?
        };
        // Connect the stem line directly to the first tap's back arm.
        let stem_back = match way.as_str() {
            "e" => "w",
            "w" => "e",
            "n" => "s",
            _ => "n",
        };
        let first_id = chain[0].id.clone();
        let first_ref = format!("{first_id}.{stem_back}");
        let mut refs = std::mem::take(&mut run.refs);
        let pieces: Vec<Connection> = std::mem::take(&mut run.pieces)
            .into_iter()
            .filter(|c| c.src != "__STEM__" && c.dst != "__STEM__")
            .collect();
        drop(run);
        drop(p);
        refs.insert(stem_use, first_ref);

        let is_vertical = way == "n" || way == "s";
        if way == "w" {
            chain.reverse();
        }
        // Replace `tee_id` in place and splice any extra taps next to it.
        let mut extra = Vec::new();
        for t in chain {
            if t.id == tee_id {
                eqs[tee_idx] = t;
                geos.invalidate(&tee_id);
            } else {
                extra.push(t);
            }
        }
        let tee_ids: Vec<String> = std::iter::once(tee_id.clone())
            .chain(extra.iter().map(|t| t.id.clone()))
            .collect();
        eqs.splice(tee_idx + 1..tee_idx + 1, extra);
        if !is_vertical {
            headers.push(tee_ids.clone());
        }
        trunks.entry(stem_use.0).or_default().extend(pieces);
        for &(ci, end) in std::iter::once(&stem_use).chain(rest.iter()) {
            let r = &refs[&(ci, end)];
            conns[ci] = if end == 0 {
                conns[ci].with_src(r)
            } else {
                conns[ci].with_dst(r)
            };
        }
        let chosen = BranchChoice::Header {
            way: way.clone(),
            tap_arms: rest.iter().map(|u| tap_overrides.get(u).copied()).collect(),
        };
        let mut candidates = Vec::new();
        for w in ["e", "w", "n", "s"] {
            let arms_list: &[Option<char>] = if w == "n" || w == "s" {
                &[None, Some('e'), Some('w')]
            } else {
                &[None, Some('n'), Some('s')]
            };
            for &a in arms_list {
                let c = BranchChoice::Header {
                    way: w.into(),
                    tap_arms: vec![a; rest.len()],
                };
                if c != chosen && !candidates.contains(&c) {
                    candidates.push(c);
                }
            }
        }
        branches.push(BranchSite {
            key,
            tee_ids,
            chosen,
            candidates,
        });
    }

    if trunks.is_empty() {
        return Ok(conns);
    }
    let mut out = Vec::new();
    for (ci, c) in conns.into_iter().enumerate() {
        if let Some(t) = trunks.remove(&ci) {
            out.extend(t);
        }
        out.push(c);
    }
    Ok(out)
}

/// One main pipe being laid out.
struct Run<'a, 'b> {
    p: &'b Port<'a>,
    alike: bool,
    split: bool,
    kind: String,
    level: i64,
    ids: std::vec::IntoIter<String>,
    refs: HashMap<Use, String>,
    pieces: Vec<Connection>,
}

impl Run<'_, '_> {
    fn join(&mut self, a: &str, b: &str) {
        let c = if self.split {
            Connection::new(a, b, &self.kind)
        } else {
            Connection::new(b, a, &self.kind)
        };
        self.pieces.push(c);
    }

    fn tee(&mut self, arms: &str) -> Equipment {
        self.tee_at(arms, self.level, None)
    }

    fn tee_at(&mut self, arms: &str, level: i64, elevation: Option<i64>) -> Equipment {
        let mut params = Params::new();
        params.insert("arms".into(), Value::from(arms));
        let mut eq = Equipment::new(&self.ids.next().unwrap(), "tee", Some(level), params);
        eq.elevation = elevation;
        eq
    }

    /// Main pipe from ``start`` running horizontally ``way`` ("e" / "w");
    /// the lines cut into it in order. Returns its taps, nearest first.
    fn run(
        &mut self,
        start: &str,
        way: &str,
        lines: &[Use],
        tap_overrides: &HashMap<Use, char>,
    ) -> Result<Vec<Equipment>> {
        let p = self.p;
        let sign = if way == "e" { 1 } else { -1 };
        let back = if way == "e" { "w" } else { "e" };
        let key = |u: Use| (p.ahead(u, sign), sign * p.rel(u) > 0, sign * p.rel(u));
        let mut last = lines[0];
        for &u in &lines[1..] {
            if key(u) > key(last) {
                last = u;
            }
        }
        let straight = !(self.alike && !p.level_run(last, sign)?);
        let mut taps: Vec<Use> = lines.iter().copied().filter(|&u| u != last || !straight).collect();
        taps.sort_by_key(|&u| sign * p.rel(u));
        let mut chain = Vec::new();
        let mut prev = start.to_string();
        let n = taps.len();
        for (k, &u) in taps.iter().enumerate() {
            let end = k == n - 1 && !straight;
            let arm = match tap_overrides.get(&u) {
                Some(&c) if c == 'n' || c == 's' => c.to_string(),
                _ => p.arm_of(u, way, !end)?,
            };
            let arms = if end {
                format!("{back}{arm}")
            } else {
                format!("{back}{way}{arm}")
            };
            let tee = self.tee(&arms);
            self.join(&prev, &format!("{}.{}", tee.id, back));
            self.refs.insert(u, format!("{}.{}", tee.id, arm));
            prev = format!("{}.{}", tee.id, way);
            chain.push(tee);
        }
        if straight {
            self.refs.insert(last, prev);
        }
        Ok(chain)
    }

    /// Vertical main pipe from ``start`` running ``way`` ("n" / "s");
    /// lines branch horizontally ('e' / 'w'). Returns (taps, pending_offsets).
    fn run_vertical(
        &mut self,
        start: &str,
        way: &str,
        lines: &[Use],
        tap_overrides: &HashMap<Use, char>,
        settle_base: bool,
        owner_side: char,
    ) -> Result<(Vec<Equipment>, HashMap<String, i64>)> {
        let p = self.p;
        let sign_y: i64 = if way == "n" { 1 } else { -1 };
        let back = if way == "n" { "s" } else { "n" };
        let owner_tier = p.by_id.get(p.owner_id).map_or(self.level, |o| o.tier());

        let y_rank = |u: Use| -> (i64, i64, usize) {
            match p.other(u) {
                Some(o) => (sign_y * o.tier(), sign_y * o.elevation.unwrap_or(0), u.0),
                None => (0, 0, u.0),
            }
        };
        let mut sorted: Vec<Use> = lines.to_vec();
        sorted.sort_by_key(|&u| y_rank(u));

        // Let the furthest line continue straight out the end only if it actually
        // lies beyond the last tap in `way` or faces `back` (e.g. an upper drum).
        let last = *sorted.last().unwrap();
        let last_tier = p.other(last).map_or(self.level, |o| o.tier());
        let last_face = p.faces(last)?;
        let straight = !self.alike
            && (sign_y * (last_tier - self.level) > 0
                || (way == "n" && last_face == "S")
                || (way == "s" && last_face == "N"));

        let taps: Vec<Use> = if straight {
            sorted[..sorted.len() - 1].to_vec()
        } else {
            sorted
        };

        // Determine each tap's level (monotonic along `way`).
        let mut tap_levels: Vec<i64> = Vec::with_capacity(taps.len());
        let mut cur_lv = self.level;
        for &u in &taps {
            let target = p.other(u).map_or(cur_lv, |o| o.tier());
            if way == "n" {
                cur_lv = cur_lv.max(target);
            } else {
                cur_lv = cur_lv.min(target).max(0);
            }
            tap_levels.push(cur_lv);
        }

        // Count taps sharing each level so we can stack them cleanly at 3-cell pitch.
        let mut level_counts: HashMap<i64, i64> = HashMap::new();
        for &lv in &tap_levels {
            *level_counts.entry(lv).or_default() += 1;
        }
        let mut level_seen: HashMap<i64, i64> = HashMap::new();
        let mut pending_offsets: HashMap<String, i64> = HashMap::new();

        let mut chain = Vec::new();
        let mut prev = start.to_string();
        let n = taps.len();
        for (k, (&u, &lv)) in taps.iter().zip(&tap_levels).enumerate() {
            let end = k == n - 1 && !straight;
            let arm = match tap_overrides.get(&u) {
                Some(&c) if c == 'e' || c == 'w' => c.to_string(),
                _ => {
                    if p.rel(u) < 0 {
                        "w".to_string()
                    } else {
                        "e".to_string()
                    }
                }
            };
            let arms = if end {
                format!("{back}{arm}")
            } else {
                format!("{back}{way}{arm}")
            };
            let idx_in_lv = *level_seen.entry(lv).or_default();
            *level_seen.get_mut(&lv).unwrap() += 1;
            let cnt = level_counts[&lv];
            let (elev, stack_off) = if settle_base && lv == owner_tier && (owner_side == 'N' || owner_side == 'S') {
                (None, Some(3 * idx_in_lv))
            } else if cnt > 1 {
                let off = if way == "n" {
                    3 * idx_in_lv
                } else {
                    3 * (cnt - 1 - idx_in_lv)
                };
                (Some(off), None)
            } else {
                (None, None)
            };
            let tee = self.tee_at(&arms, lv, elev);
            if let Some(off) = stack_off {
                pending_offsets.insert(tee.id.clone(), off);
            }
            self.join(&prev, &format!("{}.{}", tee.id, back));
            self.refs.insert(u, format!("{}.{}", tee.id, arm));
            prev = format!("{}.{}", tee.id, way);
            chain.push(tee);
        }
        if straight {
            self.refs.insert(last, prev);
        }
        Ok((chain, pending_offsets))
    }
}

/// Candidate `Single` choices for a 2-branch shared port (`us.len() == 2`).
fn single_shared_candidates(side: char) -> Vec<BranchChoice> {
    let mut out: Vec<BranchChoice> = Vec::new();
    let push_pairs = |out: &mut Vec<BranchChoice>, stem: char, pairs: &[(char, char)]| {
        for &(a, b) in pairs {
            for arms in [vec![a, b], vec![b, a]] {
                let c = BranchChoice::Single { stem: Some(stem), arms };
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    };
    let straight = opposite_arm(side);
    match side {
        'E' => {
            // Straight into W: wen, wes, nsw
            push_pairs(&mut out, straight, &[('e', 'n'), ('e', 's'), ('n', 's')]);
            // Turn into vertical stem: nse / nsw
            push_pairs(&mut out, 's', &[('n', 'e'), ('n', 'w')]);
            push_pairs(&mut out, 'n', &[('s', 'e'), ('s', 'w')]);
        }
        'W' => {
            // Straight into E: wen, wes, nse
            push_pairs(&mut out, straight, &[('w', 'n'), ('w', 's'), ('n', 's')]);
            push_pairs(&mut out, 's', &[('n', 'w'), ('n', 'e')]);
            push_pairs(&mut out, 'n', &[('s', 'w'), ('s', 'e')]);
        }
        'N' => {
            // Straight up into S: nse, nsw, swe
            push_pairs(&mut out, straight, &[('n', 'e'), ('n', 'w'), ('w', 'e')]);
            // Turn into horizontal header: wen / wes
            push_pairs(&mut out, 'w', &[('e', 'n'), ('e', 's')]);
            push_pairs(&mut out, 'e', &[('w', 'n'), ('w', 's')]);
        }
        _ => {
            // 'S': straight down into N: nse, nsw, nwe
            push_pairs(&mut out, straight, &[('s', 'e'), ('s', 'w'), ('w', 'e')]);
            push_pairs(&mut out, 'w', &[('e', 's'), ('e', 'n')]);
            push_pairs(&mut out, 'e', &[('w', 's'), ('w', 'n')]);
        }
    }
    out
}

/// Candidate `Header` choices for a multi-branch shared port (`us.len() >= 3` or `alike`).
fn header_shared_candidates(
    side: char,
    ns: bool,
    default_way: &str,
    m: usize,
    chosen: &BranchChoice,
) -> Vec<BranchChoice> {
    let mut out: Vec<BranchChoice> = Vec::new();
    let mut push = |c: BranchChoice| {
        if c != *chosen && !out.contains(&c) {
            out.push(c);
        }
    };
    // Flip all horizontal tap arms to N or S on the default horizontal way.
    for arm in ['n', 's'] {
        push(BranchChoice::Header {
            way: default_way.into(),
            tap_arms: vec![Some(arm); m],
        });
    }
    // Single-tap arm overrides on the default horizontal way (for moderate fanout).
    if m <= 6 {
        for k in 0..m {
            for arm in ['n', 's'] {
                let mut v = vec![None; m];
                v[k] = Some(arm);
                push(BranchChoice::Header {
                    way: default_way.into(),
                    tap_arms: v,
                });
            }
        }
    }
    // Alternative horizontal directions for N/S ports.
    if ns {
        for w in ["e", "w", "we"] {
            if w != default_way {
                push(BranchChoice::Header {
                    way: w.into(),
                    tap_arms: vec![None; m],
                });
            }
        }
    }
    // Vertical main-pipe candidates (nse / nsw).
    let v_ways = if side == 'S' { ["s", "n"] } else { ["n", "s"] };
    for w in v_ways {
        push(BranchChoice::Header {
            way: w.into(),
            tap_arms: vec![None; m],
        });
        for arm in ['e', 'w'] {
            push(BranchChoice::Header {
                way: w.into(),
                tap_arms: vec![Some(arm); m],
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn auto_tees(
    eqs: &mut Vec<Equipment>,
    conns: Vec<Connection>,
    geos: &Geos,
    pending: &mut Vec<PendingTee>,
    headers: &mut Vec<Vec<String>>,
    owners: &mut IndexMap<String, String>,
    branches: &mut Vec<BranchSite>,
    edges: &HashMap<String, String>,
    choices: &HashMap<BranchKey, BranchChoice>,
) -> Result<Vec<Connection>> {
    let mut uses: IndexMap<(String, String), Vec<Use>> = IndexMap::new();
    for (ci, c) in conns.iter().enumerate() {
        for (end, (e, p)) in c.ends().iter().enumerate() {
            uses.entry((e.to_string(), p.to_string())).or_default().push((ci, end));
        }
    }
    let mut by_id: HashMap<String, Equipment> = eqs.iter().map(|e| (e.id.clone(), e.clone())).collect();
    let top = eqs.iter().map(|e| e.tier()).max().unwrap_or(0);
    let mut conns = conns;
    let mut trunks: HashMap<usize, Vec<Connection>> = HashMap::new();

    for ((owner_id, pname), us) in &uses {
        if us.len() < 2 || !by_id.contains_key(owner_id) {
            continue;
        }
        let owner = by_id[owner_id].clone();
        let owner_geo = geos.get(&owner)?;
        let Some(&port) = owner_geo.ports.get(pname) else {
            continue;
        };
        let roles: Vec<usize> = {
            let mut r: Vec<usize> = us.iter().map(|u| u.1).collect();
            r.sort();
            r.dedup();
            r
        };
        if roles.len() > 1 {
            return Err(Error::Value(format!(
                "port {owner_id}.{pname} is both the start and the end of lines"
            )));
        }
        let order: HashMap<String, usize> = eqs.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
        let base_id = format!("{TAP_PREFIX}{owner_id}_{pname}");
        let mut ids = vec![base_id.clone()];
        for k in 2..us.len() + 2 {
            ids.push(format!("{base_id}_{k}"));
        }
        for t in &ids {
            if by_id.contains_key(t) {
                return Err(Error::Value(format!("duplicate id {}", pyval::str_repr(t))));
            }
        }
        let side = port.side;
        let mut level = owner.tier();
        let mut settle = false;
        let ns = side == 'N' || side == 'S';
        if ns {
            let mut levels = Vec::new();
            for &(ci, e) in us {
                if let Some(o) = by_id.get(conns[ci].end(1 - e).0) {
                    if !geos.get(o)?.off_sheet {
                        levels.push(o.tier());
                    }
                }
            }
            let back = if side == 'S' {
                !levels.is_empty() && *levels.iter().min().unwrap() > owner.tier()
            } else {
                !levels.is_empty() && *levels.iter().max().unwrap() < owner.tier()
            };
            if side == 'S' && owner.tier() > 0 && !back {
                level -= 1;
            } else if side == 'N' && owner.tier() < top && !back {
                level += 1;
            } else {
                settle = true;
            }
        }
        let across = if side == 'N' { "s" } else { "n" };
        let mut p = Port {
            conns: &conns,
            by_id: &by_id,
            order,
            n_eqs: eqs.len() as i64,
            edges,
            geos,
            owner_id,
            level,
            across,
            pipe_h: None,
        };
        if level == owner.level.unwrap() && !owner_geo.off_sheet {
            let h = p.height(&owner, &side.to_string(), port.offset)?;
            p.pipe_h = Some(
                h + match side {
                    'N' => 2,
                    'S' => -2,
                    _ => 0,
                },
            );
        }
        let kind = conns[us[0].0].kind.clone();
        let mut sides: Vec<bool> = us.iter().map(|&u| p.rel(u) < 0).collect();
        sides.dedup();
        let one_way = {
            let mut s = sides.clone();
            s.sort();
            s.dedup();
            s.len() == 1
        };
        let alike = one_way && !us.iter().any(|&u| p.at_edge(u)) && {
            let mut f: Vec<String> = us.iter().map(|&u| p.far_end(u)).collect();
            f.sort();
            f.dedup();
            f.len() == 1
        };
        let split = roles == [0];
        let made = trunks.get(&us[0].0).map_or(0, |v| v.len());
        let port_ref = format!("{owner_id}.{pname}");
        let west: Vec<Use> = us.iter().copied().filter(|&u| p.rel(u) < 0).collect();
        let east: Vec<Use> = us.iter().copied().filter(|&u| p.rel(u) >= 0).collect();
        let mut at = p.order[owner_id.as_str()] + 1;
        let branch_key = BranchKey::SharedPort(owner_id.clone(), pname.clone());
        let choice_opt = choices.get(&branch_key);

        let default_way = if ns && !west.is_empty() && !east.is_empty() {
            "we".to_string()
        } else if !ns {
            side.to_ascii_lowercase().to_string()
        } else if 2 * east.len() >= us.len() {
            "e".to_string()
        } else {
            "w".to_string()
        };

        let mut run = Run {
            p: &p,
            alike,
            split,
            kind,
            level,
            ids: ids.into_iter(),
            refs: HashMap::new(),
            pieces: Vec::new(),
        };

        let mut is_vertical_header = false;
        let mut vertical_offsets: HashMap<String, i64> = HashMap::new();
        let chosen: BranchChoice;

        let placed: Vec<Equipment> = match choice_opt {
            Some(BranchChoice::Single {
                stem: Some(stem_c),
                arms,
            }) if us.len() == 2 && !alike && arms.len() == 2 => {
                let arms_str = canonical_arms(&[*stem_c, arms[0], arms[1]]);
                let tee = run.tee(&arms_str);
                run.join(&port_ref, &format!("{}.{stem_c}", tee.id));
                run.refs.insert(us[0], format!("{}.{}", tee.id, arms[0]));
                run.refs.insert(us[1], format!("{}.{}", tee.id, arms[1]));
                if *stem_c == 'e' {
                    at -= 1;
                }
                chosen = BranchChoice::Single {
                    stem: Some(*stem_c),
                    arms: arms.clone(),
                };
                vec![tee]
            }
            Some(BranchChoice::Header { way, tap_arms }) if way == "n" || way == "s" => {
                is_vertical_header = true;
                let overrides: HashMap<Use, char> = if tap_arms.len() == us.len() {
                    us.iter()
                        .copied()
                        .zip(tap_arms.iter().copied())
                        .filter_map(|(u, a)| a.map(|c| (u, c)))
                        .collect()
                } else {
                    HashMap::new()
                };
                let (chain, offs) = run.run_vertical(&port_ref, way, us, &overrides, settle, side)?;
                vertical_offsets = offs;
                chosen = BranchChoice::Header {
                    way: way.clone(),
                    tap_arms: tap_arms.clone(),
                };
                chain
            }
            Some(BranchChoice::Header { way, tap_arms }) => {
                let overrides: HashMap<Use, char> = if tap_arms.len() == us.len() {
                    us.iter()
                        .copied()
                        .zip(tap_arms.iter().copied())
                        .filter_map(|(u, a)| a.map(|c| (u, c)))
                        .collect()
                } else {
                    HashMap::new()
                };
                chosen = BranchChoice::Header {
                    way: way.clone(),
                    tap_arms: tap_arms.clone(),
                };
                if way == "we" && !west.is_empty() && !east.is_empty() {
                    let riser = if side == 'N' { "s" } else { "n" };
                    let mid = run.tee(&format!("{riser}we"));
                    run.join(&port_ref, &format!("{}.{}", mid.id, riser));
                    let mut w_chain = run.run(&format!("{}.w", mid.id), "w", &west, &overrides)?;
                    let e_chain = run.run(&format!("{}.e", mid.id), "e", &east, &overrides)?;
                    w_chain.reverse();
                    w_chain.push(mid);
                    w_chain.extend(e_chain);
                    w_chain
                } else {
                    let w = if way == "w" { "w" } else { "e" };
                    let mut chain = run.run(&port_ref, w, us, &overrides)?;
                    if w == "w" {
                        chain.reverse();
                        at -= 1;
                    }
                    chain
                }
            }
            _ => {
                let no_overrides = HashMap::new();
                let placed = if default_way == "we" {
                    let riser = if side == 'N' { "s" } else { "n" };
                    let mid = run.tee(&format!("{riser}we"));
                    run.join(&port_ref, &format!("{}.{}", mid.id, riser));
                    let mut w_chain = run.run(&format!("{}.w", mid.id), "w", &west, &no_overrides)?;
                    let e_chain = run.run(&format!("{}.e", mid.id), "e", &east, &no_overrides)?;
                    w_chain.reverse();
                    w_chain.push(mid);
                    w_chain.extend(e_chain);
                    w_chain
                } else {
                    let mut chain = run.run(&port_ref, &default_way, us, &no_overrides)?;
                    if default_way == "w" {
                        chain.reverse();
                        at -= 1;
                    }
                    chain
                };
                if us.len() == 2 && !alike && placed.len() == 1 {
                    let stem_c = if default_way == "we" {
                        if side == 'N' { 's' } else { 'n' }
                    } else if default_way == "e" {
                        'w'
                    } else {
                        'e'
                    };
                    let arm_char = |u: Use| -> char {
                        run.refs[&u]
                            .split_once('.')
                            .and_then(|(_, p)| p.chars().next())
                            .unwrap_or('e')
                    };
                    chosen = BranchChoice::Single {
                        stem: Some(stem_c),
                        arms: vec![arm_char(us[0]), arm_char(us[1])],
                    };
                } else {
                    chosen = BranchChoice::Header {
                        way: default_way.clone(),
                        tap_arms: vec![None; us.len()],
                    };
                }
                placed
            }
        };

        let refs = std::mem::take(&mut run.refs);
        let pieces = std::mem::take(&mut run.pieces);
        drop(run);
        drop(p);
        trunks.entry(us[0].0).or_default().extend(pieces);
        eqs.splice(at..at, placed.iter().cloned());
        let tee_ids: Vec<String> = placed.iter().map(|t| t.id.clone()).collect();
        if !is_vertical_header {
            headers.push(tee_ids.clone());
        }
        if alike && !is_vertical_header {
            for t in &placed {
                owners.insert(t.id.clone(), owner_id.clone());
            }
        }
        for tee in &placed {
            by_id.insert(tee.id.clone(), tee.clone());
            if is_vertical_header {
                if let Some(&off) = vertical_offsets.get(&tee.id) {
                    pending.push(PendingTee {
                        tee: tee.id.clone(),
                        owner: owner_id.clone(),
                        port: pname.clone(),
                        side,
                        stack_offset: off,
                    });
                }
            } else if settle {
                pending.push(PendingTee {
                    tee: tee.id.clone(),
                    owner: owner_id.clone(),
                    port: pname.clone(),
                    side,
                    stack_offset: 0,
                });
            }
        }
        let candidates = if us.len() == 2 && !alike {
            single_shared_candidates(side)
                .into_iter()
                .filter(|c| *c != chosen)
                .collect()
        } else {
            header_shared_candidates(side, ns, &default_way, us.len(), &chosen)
        };
        branches.push(BranchSite {
            key: branch_key,
            tee_ids,
            chosen,
            candidates,
        });

        let back = ns && !split && us.iter().all(|&(ci, _)| conns[ci].recycle);
        for &(ci, end) in us {
            let r = &refs[&(ci, end)];
            let c = if end == 0 {
                conns[ci].with_src(r)
            } else {
                conns[ci].with_dst(r)
            };
            conns[ci] = if back { c.with_recycle(false) } else { c };
        }
        if back {
            let pieces = trunks.get_mut(&us[0].0).unwrap();
            for c in pieces[made..].iter_mut() {
                c.recycle = true;
            }
        }
    }

    let mut out = Vec::new();
    for (ci, c) in conns.into_iter().enumerate() {
        if let Some(t) = trunks.remove(&ci) {
            out.extend(t);
        }
        out.push(c);
    }
    Ok(out)
}
