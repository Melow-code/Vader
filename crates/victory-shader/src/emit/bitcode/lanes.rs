//! Test code: a written compute module run on the CPU, lane by lane ([`Module::run_lanes`]), so
//! that what a translation computes can be compared with the console's on a machine without a
//! card, and two translations of one program with each other, thread by thread and instruction
//! by instruction. What is run is the module [`Module::write`] serialises, not its bytes: a
//! mistake in the bitcode writer itself is the card's and the validator's to find.
//!
//! What it models:
//!
//! - one thread group of a compute program of `n` by 1 by 1 threads, the first of its dispatch,
//!   in host waves of 32 lanes ([`WAVE`]; thread `t` is lane `t % 32` of wave `t / 32`, the last
//!   wave may have fewer);
//! - convergence per block: the lanes of a wave that are in one block take it together, an
//!   instruction in all of them before the next, the block that comes first in a weak topological
//!   order before others, so lanes that parted meet again where their paths do. A wave operation
//!   sees the lanes in its block. (A card may also keep lanes that left a loop early apart from
//!   then on, which this does not show.)
//! - the host waves take turns between two group barriers, in the order given. One order is one
//!   run a card may take, not all of them: a race in the shared memory is not found.
//! - integer code, shared memory of dwords with its atomics, `cbufferLoadLegacy` of one constant
//!   buffer and `rawBufferStore` to one raw buffer, in dwords;
//! - a value nothing defined (`undef`, shared memory nothing wrote, a shift by the width or more,
//!   a division by zero) as such. `and` and `or` with the constant that decides alone, and a
//!   select of two equal arms, are defined; `WaveReadLaneFirst` and a store to the shared memory
//!   pass it on.
//!
//! What it refuses (`Err`, never a value made up):
//!
//! - any other stage or group shape, a group of another size than asked to run, shared memory of
//!   anything but dwords, constant tables, a second constant or raw buffer;
//! - float arithmetic, compares and wave operations, loads from buffers, textures, and every
//!   operation not named in [`Module::step`];
//! - a value nothing defined where a branch, a wave operation (but the one above), an address, an
//!   atomic or a store to the buffer reads it;
//! - a meeting not every thread of the group comes to, at the same `barrier` instruction: waves
//!   at two barriers do not let each other go, and a thread that ended or is elsewhere does not
//!   count as there. (The same barrier in two passes of a loop is not told apart.)
//! - lanes of one wave at different places of one block, no end.

use super::{Module, Op, V};

thread_local! {
    /// `Some`: the modules this thread writes are kept, as written.
    static WRITTEN: std::cell::RefCell<Option<Vec<Written>>> = const { std::cell::RefCell::new(None) };
}

/// A module that was written.
pub(crate) struct Written {
    pub module: Module,
    /// What it was written as.
    pub bitcode: Vec<u8>,
    /// Whether it was lowered as a folded program: the lowering's own word
    /// (`lower::with_folded`), not a guess from what came out.
    pub folded: bool,
}

/// Keeps `m`, written as `bitcode`, where a test asked for it ([`written`]).
pub(super) fn keep(m: &Module, bitcode: &[u8]) {
    WRITTEN.with_borrow_mut(|kept| {
        if let Some(kept) = kept {
            let folded = crate::emit::lower::in_folded();
            kept.push(Written { module: m.clone(), bitcode: bitcode.to_vec(), folded });
        }
    });
}

/// The modules `f` writes on this thread.
pub(crate) fn written<R>(f: impl FnOnce() -> R) -> (R, Vec<Written>) {
    let was = WRITTEN.replace(Some(Vec::new()));
    let r = f();
    (r, WRITTEN.replace(was).unwrap_or_default())
}

impl Module {
    /// The function's body as text, a line an instruction.
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        let name = |v: V| match v {
            V::Inst(i) => format!("%{i}"),
            V::Const(c) => format!("{:?}", self.consts[c as usize].1),
            V::Global(g) => format!("@{}", self.globals[g as usize].name),
            V::Func(f) => format!("@{}", self.funcs[f as usize].name),
        };
        for (b, block) in self.blocks.iter().enumerate() {
            out.push_str(&format!("block {b}:\n"));
            for &i in block.phis.iter().chain(&block.body) {
                let inst = &self.insts[i as usize];
                let what = match &inst.op {
                    Op::Call(f, args) => format!("{}({})", self.funcs[*f as usize].name, args.iter().map(|&a| name(a)).collect::<Vec<_>>().join(", ")),
                    Op::Phi(from) => format!("phi {}", from.iter().map(|&(v, b)| format!("[{} from {b}]", name(v))).collect::<Vec<_>>().join(" ")),
                    Op::Bin(op, a, b) => format!("{op:?} {}, {}", name(*a), name(*b)),
                    Op::Cast(op, a) => format!("{op:?} {} to {:?}", name(*a), self.types[inst.ty.0 as usize]),
                    Op::Cmp(p, a, b) => format!("cmp{p} {}, {}", name(*a), name(*b)),
                    Op::Select(c, t, f) => format!("select {}, {}, {}", name(*c), name(*t), name(*f)),
                    Op::Extract(a, n) => format!("extract {}, {n}", name(*a)),
                    Op::Gep(_, p, at) => format!("gep {} {}", name(*p), at.iter().map(|&a| name(a)).collect::<Vec<_>>().join(", ")),
                    Op::Load(p) => format!("load {}", name(*p)),
                    Op::VolatileLoad(p) => format!("load volatile {}", name(*p)),
                    Op::Store(p, v) => format!("store {}, {}", name(*p), name(*v)),
                    Op::AtomicRmw(op, p, v) => format!("atomic {op:?} {}, {}", name(*p), name(*v)),
                    Op::CmpXchg(p, c, n) => format!("cmpxchg {}, {}, {}", name(*p), name(*c), name(*n)),
                };
                out.push_str(&format!("  %{i} = {what}\n"));
            }
            out.push_str(&format!("  {:?}\n", block.term));
        }
        out
    }
}

/// A value in one lane: nothing defined, a number (an integer of its type's width, a float's
/// bits, an address in the shared memory), or a struct of numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum X {
    U,
    S(u64),
    A([u64; 4]),
}

/// Lanes in a host wave.
pub(crate) const WAVE: usize = 32;

/// What a group of threads is run with.
pub(crate) struct Run<'a> {
    /// Threads in the group (the module's own number).
    pub threads: u32,
    /// The constant buffer's dwords.
    pub constants: &'a [u32],
    /// Dwords of the one buffer the program writes.
    pub out: usize,
    /// What the shared memory holds at the start (`None`: nothing defined; a card leaves there
    /// what the last program wrote).
    pub memory: Option<u32>,
    /// The host waves, each once, run in this order between two meetings (any order is one the
    /// card may take).
    pub order: &'a [u32],
}

/// What a run leaves: the buffer, and every instruction's value in every thread (the last one).
pub(crate) struct Ran {
    pub out: Vec<u32>,
    pub values: Vec<Vec<Option<X>>>,
}

struct Thread {
    block: usize,
    from: usize,
    /// Next in the block's body; `joined`: its joins have their values.
    at: usize,
    joined: bool,
    /// At a group barrier.
    met: bool,
    done: bool,
}

impl Module {
    fn width(&self, ty: super::Ty) -> Option<u32> {
        match self.types[ty.0 as usize] {
            super::TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    fn constant_x(&self, c: u32) -> X {
        let (ty, k) = &self.consts[c as usize];
        match k {
            super::Const::Int(x) => X::S(*x as u64 & ones(self.width(*ty).unwrap_or(64))),
            super::Const::Float(bits) => X::S(u64::from(*bits)),
            super::Const::Undef => X::U,
            super::Const::Aggregate(of) => {
                let mut a = [0; 4];
                for (n, &c) in of.iter().enumerate() {
                    match (a.get_mut(n), self.constant_x(c)) {
                        (Some(to), X::S(x)) => *to = x,
                        _ => return X::U,
                    }
                }
                X::A(a)
            }
        }
    }

    /// Blocks in an order that has a loop's blocks before what follows the loop (a weak
    /// topological order): each block's place.
    fn places(&self) -> Vec<usize> {
        fn order(m: &Module, nodes: &[usize], out: &mut Vec<usize>) {
            // Strongly connected parts (Tarjan), which come out last ones first.
            let inside: std::collections::HashSet<usize> = nodes.iter().copied().collect();
            let mut index = std::collections::HashMap::new();
            let mut low = std::collections::HashMap::new();
            let (mut stack, mut on, mut parts) = (Vec::new(), std::collections::HashSet::new(), Vec::new());
            #[allow(clippy::too_many_arguments)]
            fn visit(
                m: &Module,
                n: usize,
                inside: &std::collections::HashSet<usize>,
                index: &mut std::collections::HashMap<usize, usize>,
                low: &mut std::collections::HashMap<usize, usize>,
                stack: &mut Vec<usize>,
                on: &mut std::collections::HashSet<usize>,
                parts: &mut Vec<Vec<usize>>,
            ) {
                let i = index.len();
                index.insert(n, i);
                low.insert(n, i);
                stack.push(n);
                on.insert(n);
                for &s in super::successors(m.blocks[n].term).iter().filter(|s| inside.contains(s)) {
                    if !index.contains_key(&s) {
                        visit(m, s, inside, index, low, stack, on, parts);
                        low.insert(n, low[&n].min(low[&s]));
                    } else if on.contains(&s) {
                        low.insert(n, low[&n].min(index[&s]));
                    }
                }
                if low[&n] == index[&n] {
                    let mut part = Vec::new();
                    while let Some(s) = stack.pop() {
                        on.remove(&s);
                        part.push(s);
                        if s == n {
                            break;
                        }
                    }
                    part.reverse();
                    parts.push(part);
                }
            }
            for &n in nodes {
                if !index.contains_key(&n) {
                    visit(m, n, &inside, &mut index, &mut low, &mut stack, &mut on, &mut parts);
                }
            }
            for part in parts.into_iter().rev() {
                // (A part's first block is the one it was entered at: the loop's head.)
                out.push(part[0]);
                if part.len() > 1 {
                    order(m, &part[1..], out);
                }
            }
        }
        let mut out = Vec::new();
        order(self, &(0..self.blocks.len()).collect::<Vec<_>>(), &mut out);
        let mut places = vec![usize::MAX; self.blocks.len()];
        for (place, &b) in out.iter().enumerate() {
            places[b] = place;
        }
        places
    }

    /// Runs the function for one thread group, as a card with waves of [`WAVE`] lanes may: see
    /// the module's comment for what that is, and for what is refused (`Err`).
    pub(crate) fn run_lanes(&self, run: &Run) -> Result<Ran, String> {
        match self.group_size() {
            Some([n, 1, 1]) if n == run.threads && n > 0 => {}
            Some(size) => return Err(format!("{} threads of a group of {size:?}", run.threads)),
            None => return Err("not a compute program".into()),
        }
        let places = self.places();
        let threads = run.threads as usize;
        let wave = WAVE;
        let lds = match self.globals.iter().find(|g| g.name == "lds") {
            None => 0,
            Some(g) => match self.types[g.ty.0 as usize] {
                super::TypeDef::Array(n, of) if self.width(of) == Some(32) => n as usize,
                _ => return Err("shared memory of something else than dwords".into()),
            },
        };
        let mut memory: Vec<Option<u32>> = vec![run.memory; lds];
        let mut out = vec![0u32; run.out];
        let mut values: Vec<Vec<Option<X>>> = vec![vec![None; self.insts.len()]; threads];
        let mut at: Vec<Thread> = (0..threads).map(|_| Thread { block: 0, from: usize::MAX, at: 0, joined: false, met: false, done: false }).collect();
        let waves = threads.div_ceil(wave);
        let mut named = run.order.to_vec();
        named.sort_unstable();
        if !named.iter().copied().eq(0..waves as u32) {
            return Err(format!("{:?} is no order of {waves} host waves", run.order));
        }
        let mut buffers = Buffers::default();
        let mut waiting = vec![false; waves];
        let mut steps = 0u32;
        loop {
            let mut moved = false;
            for &w in run.order {
                let w = w as usize;
                let lanes = w * wave..((w + 1) * wave).min(threads);
                if waiting[w] || lanes.clone().all(|t| at[t].done) {
                    continue;
                }
                moved = true;
                // (some blocks, then the next wave's turn: a wave may wait in a loop for another)
                for _ in 0..64 {
                    let Some(block) = lanes.clone().filter(|&t| !at[t].done).map(|t| at[t].block).min_by_key(|&b| places[b]) else {
                        break;
                    };
                    steps += 1;
                    if steps > 1 << 20 {
                        return Err("no end".into());
                    }
                    let here: Vec<usize> = lanes.clone().filter(|&t| !at[t].done && at[t].block == block).collect();
                    let from = at[here[0]].at;
                    if here.iter().any(|&t| at[t].at != from) {
                        return Err(format!("block {block}: lanes at different places"));
                    }
                    let b = &self.blocks[block];
                    if !at[here[0]].joined {
                        for &t in &here {
                            let mut joined = Vec::new();
                            for &p in &b.phis {
                                let Op::Phi(of) = &self.insts[p as usize].op else { return Err("a join".into()) };
                                let v = of.iter().find(|x| x.1 == at[t].from).ok_or_else(|| format!("%{p}: no value from block {}", at[t].from))?;
                                joined.push((p, self.value(&values[t], v.0)?));
                            }
                            for (p, x) in joined {
                                values[t][p as usize] = Some(x);
                            }
                            at[t].joined = true;
                        }
                    }
                    let mut met = false;
                    for (n, &i) in b.body.iter().enumerate().skip(from) {
                        if let Op::Call(f, args) = &self.insts[i as usize].op
                            && self.funcs[*f as usize].name == "dx.op.barrier"
                            && self.int_value(args[1]).ok_or_else(|| format!("%{i}: a barrier of no constant kind"))? & 1 != 0
                        {
                            for &t in &here {
                                at[t].at = n;
                                at[t].met = true;
                            }
                            met = true;
                            break;
                        }
                        self.step(i, &here, run, &mut values, &mut memory, &mut out, &mut buffers)?;
                    }
                    if met {
                        waiting[w] = true;
                        break;
                    }
                    for &t in &here {
                        let to = match b.term.ok_or_else(|| format!("block {block}: no end"))? {
                            super::Term::Ret => {
                                at[t].done = true;
                                continue;
                            }
                            super::Term::Br(to) => to,
                            super::Term::CondBr(c, yes, no) => match self.value(&values[t], c)? {
                                X::S(x) => {
                                    if x != 0 {
                                        yes
                                    } else {
                                        no
                                    }
                                }
                                _ => return Err(format!("block {block}, thread {t}: a branch on a value nothing defined")),
                            },
                        };
                        at[t] = Thread { block: to, from: block, at: 0, joined: false, met: false, done: false };
                    }
                }
            }
            if at.iter().all(|t| t.done) {
                return Ok(Ran { out, values });
            }
            let all_wait = (0..waves).all(|w| waiting[w] || (w * wave..((w + 1) * wave).min(threads)).all(|t| at[t].done));
            if all_wait {
                // The meeting: every thread is at this one barrier, and goes on past it.
                let place = |t: &Thread| if t.met { format!("at the barrier %{}", self.blocks[t.block].body[t.at]) } else if t.done { "at the end".into() } else { format!("in block {}", t.block) };
                let one = at.iter().position(|t| t.met).unwrap_or(0);
                if let Some(t) = (0..threads).find(|&t| !at[t].met || (at[t].block, at[t].at) != (at[one].block, at[one].at)) {
                    return Err(format!("a meeting not every thread comes to: thread {one} {}, thread {t} {}", place(&at[one]), place(&at[t])));
                }
                for t in &mut at {
                    t.at += 1;
                    t.met = false;
                }
                waiting.fill(false);
            } else if !moved {
                return Err("host waves that wait for each other".into());
            }
        }
    }

    fn value(&self, values: &[Option<X>], v: V) -> Result<X, String> {
        match v {
            V::Inst(i) => values[i as usize].ok_or_else(|| format!("%{i} read before it was made")),
            V::Const(c) => Ok(self.constant_x(c)),
            V::Global(g) if self.globals[g as usize].name == "lds" => Ok(X::S(0)),
            V::Global(g) => Err(format!("@{} is not the shared memory", self.globals[g as usize].name)),
            V::Func(_) => Err("a function as a value".into()),
        }
    }

    /// Instruction `i` in the lanes `here` of one host wave (thread numbers).
    #[allow(clippy::too_many_arguments)]
    fn step(
        &self,
        i: u32,
        here: &[usize],
        run: &Run,
        values: &mut [Vec<Option<X>>],
        memory: &mut [Option<u32>],
        out: &mut [u32],
        buffers: &mut Buffers,
    ) -> Result<(), String> {
        let wave = WAVE;
        let inst = &self.insts[i as usize];
        let bits = self.width(inst.ty);
        let wide = |ty: super::Ty| match self.types[ty.0 as usize] {
            super::TypeDef::Int(n) => Some(n),
            super::TypeDef::Float => Some(32),
            super::TypeDef::Double => Some(64),
            _ => None,
        };
        let get = |values: &[Vec<Option<X>>], t: usize, v: V| self.value(&values[t], v);
        let number = |x: X, what: &str| match x {
            X::S(x) => Ok(x),
            _ => Err(format!("%{i}: {what} nothing defined")),
        };
        if let Op::Call(f, args) = &inst.op {
            let name = self.funcs[*f as usize].name.as_str();
            let name = name.strip_prefix("dx.op.").unwrap_or(name);
            let (name, overload) = name.split_once('.').unwrap_or((name, ""));
            // What every lane here gave, by lane.
            let given = |values: &[Vec<Option<X>>], n: usize| -> Result<Vec<u64>, String> {
                here.iter().map(|&t| number(get(values, t, args[n])?, "a wave operation on a value")).collect()
            };
            let set = |values: &mut [Vec<Option<X>>], each: &dyn Fn(usize) -> X| {
                for (n, &t) in here.iter().enumerate() {
                    values[t][i as usize] = Some(each(n));
                }
            };
            match name {
                "barrier" => set(values, &|_| X::S(0)),
                "waveIsFirstLane" => set(values, &|n| X::S(u64::from(n == 0))),
                "waveGetLaneIndex" => set(values, &|n| X::S((here[n] % wave) as u64)),
                "waveGetLaneCount" => set(values, &|_| X::S(wave as u64)),
                "waveAnyTrue" => {
                    let any = given(values, 1)?.iter().any(|&x| x != 0);
                    set(values, &|_| X::S(u64::from(any)));
                }
                "waveAllTrue" => {
                    let all = given(values, 1)?.iter().all(|&x| x != 0);
                    set(values, &|_| X::S(u64::from(all)));
                }
                "waveActiveBallot" => {
                    let mut ballot = [0u64; 4];
                    for (&t, x) in here.iter().zip(given(values, 1)?) {
                        ballot[t % wave / 32] |= u64::from(x != 0) << (t % wave % 32);
                    }
                    set(values, &|_| X::A(ballot));
                }
                "waveReadLaneFirst" => {
                    let first = get(values, here[0], args[1])?;
                    set(values, &|_| first);
                }
                "waveActiveOp" | "wavePrefixOp" => {
                    let bits = bits.ok_or_else(|| format!("%{i}: {name}.{overload} is not run here"))?;
                    let x = given(values, 1)?;
                    let (op, unsigned) = (number(self.value(&[], args[2])?, "an operation")?, number(self.value(&[], args[3])?, "a sign")?);
                    let sum = |x: &[u64]| x.iter().fold(0u64, |a, &b| a.wrapping_add(b));
                    let least = |x: &[u64], sign: u64| x.iter().copied().min_by_key(|x| x ^ sign);
                    let most = |x: &[u64], sign: u64| x.iter().copied().max_by_key(|x| x ^ sign);
                    // (with the sign bit turned over, signed numbers are in the order of unsigned ones)
                    let sign = if unsigned == 0 { 1 << (bits - 1) } else { 0 };
                    let each: Vec<u64> = match (name, op) {
                        ("waveActiveOp", 0) => vec![sum(&x); x.len()],
                        ("waveActiveOp", 2 | 3) => {
                            let one = if op == 2 { least(&x, sign) } else { most(&x, sign) };
                            vec![one.ok_or("no lanes")?; x.len()]
                        }
                        ("wavePrefixOp", 0) => (0..x.len()).map(|n| sum(&x[..n])).collect(),
                        _ => return Err(format!("%{i}: {name} {op} is not run here")),
                    };
                    set(values, &|n| X::S(each[n] & ones(bits)));
                }
                // (a handle is what it was made from)
                "createHandleFromBinding" => {
                    let V::Const(binding) = args[1] else { return Err(format!("%{i}: a handle of no constant binding")) };
                    for &t in here {
                        values[t][i as usize] = Some(X::A([1, u64::from(binding), number(get(values, t, args[2])?, "a binding")?, 0]));
                    }
                }
                "createHandleFromHeap" => {
                    for &t in here {
                        let (index, sampler) = (number(get(values, t, args[1])?, "a heap index")?, number(get(values, t, args[2])?, "a heap")?);
                        values[t][i as usize] = Some(X::A([2, index, sampler, 0]));
                    }
                }
                "annotateHandle" => {
                    for &t in here {
                        values[t][i as usize] = Some(get(values, t, args[1])?);
                    }
                }
                "cbufferLoadLegacy" => {
                    if !matches!(overload, "i32" | "f32") {
                        return Err(format!("%{i}: {name}.{overload} is not run here"));
                    }
                    for &t in here {
                        one_buffer(&mut buffers.constants, get(values, t, args[1])?).map_err(|e| format!("%{i}: {e} constant buffer"))?;
                        let row = number(get(values, t, args[2])?, "a row")? as usize;
                        let mut a = [0u64; 4];
                        for (k, to) in a.iter_mut().enumerate() {
                            *to = u64::from(run.constants.get(4 * row + k).copied().unwrap_or(0));
                        }
                        values[t][i as usize] = Some(X::A(a));
                    }
                }
                "rawBufferStore" => {
                    if !matches!(overload, "i32" | "f32") {
                        return Err(format!("%{i}: {name}.{overload} is not run here"));
                    }
                    for &t in here {
                        one_buffer(&mut buffers.written, get(values, t, args[1])?).map_err(|e| format!("%{i}: {e} raw buffer"))?;
                        if get(values, t, args[3])? != X::U {
                            return Err(format!("%{i}: a store to a structured buffer is not run here"));
                        }
                        let byte = number(get(values, t, args[2])?, "a store at a place")? as usize;
                        let mask = number(get(values, t, args[8])?, "a mask")?;
                        if !byte.is_multiple_of(4) {
                            return Err(format!("%{i}: a store at byte {byte}"));
                        }
                        for k in (0..4).filter(|k| mask >> k & 1 != 0) {
                            let x = number(get(values, t, args[4 + k])?, "a store of a value").map_err(|e| format!("{e}: thread {t}, byte {}", byte + 4 * k))?;
                            *out.get_mut(byte / 4 + k).ok_or_else(|| format!("%{i}: a store past the buffer"))? = x as u32;
                        }
                        values[t][i as usize] = Some(X::S(0));
                    }
                }
                "flattenedThreadIdInGroup" => set(values, &|n| X::S(here[n] as u64)),
                "threadIdInGroup" | "threadId" => {
                    // (the group is one thread wide in the others: [`Module::run_lanes`])
                    let component = number(self.value(&[], args[1])?, "a component")?;
                    set(values, &|n| X::S(if component == 0 { here[n] as u64 } else { 0 }));
                }
                "groupId" => set(values, &|_| X::S(0)),
                _ => return Err(format!("%{i}: {name} is not run here")),
            }
            return Ok(());
        }
        for &t in here {
            let v = |v: V| get(values, t, v);
            let x = match &inst.op {
                Op::Bin(op, a, b) => {
                    let bits = bits.ok_or_else(|| format!("%{i}: a float operation is not run here"))?;
                    match (op, v(*a)?, v(*b)?) {
                        (_, X::S(a), X::S(b)) => {
                            let (sa, sb) = (signed(bits, a), signed(bits, b));
                            let r = match op {
                                super::Bin::Add => Some(a.wrapping_add(b)),
                                super::Bin::Sub => Some(a.wrapping_sub(b)),
                                super::Bin::Mul => Some(a.wrapping_mul(b)),
                                super::Bin::And => Some(a & b),
                                super::Bin::Or => Some(a | b),
                                super::Bin::Xor => Some(a ^ b),
                                // (a shift by the width or more, a division by zero: nothing defined)
                                super::Bin::Shl => (b < u64::from(bits)).then(|| a << b),
                                super::Bin::LShr => (b < u64::from(bits)).then(|| a >> b),
                                super::Bin::AShr => (b < u64::from(bits)).then(|| (sa >> b) as u64),
                                super::Bin::UDiv => a.checked_div(b),
                                super::Bin::URem => a.checked_rem(b),
                                super::Bin::SDiv => sa.checked_div(sb).map(|r| r as u64),
                            };
                            r.map_or(X::U, |r| X::S(r & ones(bits)))
                        }
                        // (what the other side decides alone)
                        (super::Bin::And, X::S(0), _) | (super::Bin::And, _, X::S(0)) => X::S(0),
                        (super::Bin::Or, X::S(k), _) | (super::Bin::Or, _, X::S(k)) if k == ones(bits) => X::S(k),
                        _ => X::U,
                    }
                }
                Op::Cmp(p, a, b) => {
                    let wide = self.width(self.type_of(*a)).ok_or_else(|| format!("%{i}: a float compare is not run here"))?;
                    match (v(*a)?, v(*b)?) {
                        (X::S(a), X::S(b)) => {
                            let (sa, sb) = (signed(wide, a), signed(wide, b));
                            use super::pred;
                            X::S(u64::from(match *p {
                                pred::EQ => a == b,
                                pred::NE => a != b,
                                pred::IUGT => a > b,
                                pred::IUGE => a >= b,
                                pred::IULT => a < b,
                                pred::IULE => a <= b,
                                pred::SGT => sa > sb,
                                pred::SGE => sa >= sb,
                                pred::SLT => sa < sb,
                                pred::SLE => sa <= sb,
                                _ => return Err(format!("%{i}: compare {p}")),
                            }))
                        }
                        _ => X::U,
                    }
                }
                Op::Select(c, yes, no) => match (v(*c)?, v(*yes)?, v(*no)?) {
                    (X::S(c), yes, no) => {
                        if c != 0 {
                            yes
                        } else {
                            no
                        }
                    }
                    (_, yes, no) if yes == no => yes,
                    _ => X::U,
                },
                Op::Cast(op, a) => {
                    let from = self.width(self.type_of(*a));
                    match (op, v(*a)?, from, bits) {
                        (_, X::U, _, _) => X::U,
                        (super::Cast::Bitcast, x, _, _) if wide(inst.ty) == wide(self.type_of(*a)) => x,
                        (super::Cast::ZExt, x, Some(_), Some(_)) => x,
                        (super::Cast::SExt, X::S(x), Some(from), Some(to)) => X::S(signed(from, x) as u64 & ones(to)),
                        (super::Cast::Trunc, X::S(x), _, Some(to)) => X::S(x & ones(to)),
                        _ => return Err(format!("%{i}: {op:?} is not run here")),
                    }
                }
                Op::Extract(a, n) => match v(*a)? {
                    X::A(a) => X::S(a[*n as usize]),
                    _ => X::U,
                },
                Op::Gep(_, p, index) => {
                    let (V::Global(_), X::S(0), [first, n]) = (*p, v(*p)?, index.as_slice()) else {
                        return Err(format!("%{i}: an address not in the shared memory"));
                    };
                    if v(*first)? != X::S(0) {
                        return Err(format!("%{i}: an address past the array"));
                    }
                    v(*n)?
                }
                Op::Load(p) | Op::VolatileLoad(p) => {
                    if bits != Some(32) {
                        return Err(format!("%{i}: a load of something else than a dword"));
                    }
                    let n = number(v(*p)?, "a load at an address")? as usize;
                    memory.get(n).ok_or_else(|| format!("%{i}: a load past the shared memory"))?.map_or(X::U, |x| X::S(u64::from(x)))
                }
                Op::Store(p, x) => {
                    if self.width(self.type_of(*x)) != Some(32) {
                        return Err(format!("%{i}: a store of something else than a dword"));
                    }
                    let n = number(v(*p)?, "a store at an address")? as usize;
                    let x = match v(*x)? {
                        X::S(x) => Some(x as u32),
                        _ => None,
                    };
                    *memory.get_mut(n).ok_or_else(|| format!("%{i}: a store past the shared memory"))? = x;
                    X::S(0)
                }
                Op::AtomicRmw(op, p, x) => {
                    let n = number(v(*p)?, "an atomic at an address")? as usize;
                    let x = number(v(*x)?, "an atomic with a value")? as u32;
                    let cell = memory.get_mut(n).ok_or_else(|| format!("%{i}: an atomic past the shared memory"))?;
                    let old = cell.ok_or_else(|| format!("%{i}: an atomic on memory nothing wrote"))?;
                    *cell = Some(match op {
                        super::Rmw::Xchg => x,
                        super::Rmw::Add => old.wrapping_add(x),
                        super::Rmw::Sub => old.wrapping_sub(x),
                        super::Rmw::And => old & x,
                        super::Rmw::Or => old | x,
                        super::Rmw::Xor => old ^ x,
                        super::Rmw::UMax => old.max(x),
                        super::Rmw::UMin => old.min(x),
                        super::Rmw::Max => (old as i32).max(x as i32) as u32,
                        super::Rmw::Min => (old as i32).min(x as i32) as u32,
                    });
                    X::S(u64::from(old))
                }
                Op::CmpXchg(p, expected, new) => {
                    let n = number(v(*p)?, "an exchange at an address")? as usize;
                    let (expected, new) = (number(v(*expected)?, "an exchange with a value")? as u32, number(v(*new)?, "an exchange with a value")? as u32);
                    let cell = memory.get_mut(n).ok_or_else(|| format!("%{i}: an exchange past the shared memory"))?;
                    let old = cell.ok_or_else(|| format!("%{i}: an exchange on memory nothing wrote"))?;
                    if old == expected {
                        *cell = Some(new);
                    }
                    X::A([u64::from(old), u64::from(old == expected), 0, 0])
                }
                Op::Phi(_) | Op::Call(..) => unreachable!(),
            };
            values[t][i as usize] = Some(x);
        }
        Ok(())
    }
}

/// The handles of the one constant buffer and the one raw buffer a run uses.
#[derive(Default)]
struct Buffers {
    constants: Option<X>,
    written: Option<X>,
}

/// `handle` is the one of the buffer used so far, if one was.
fn one_buffer(used: &mut Option<X>, handle: X) -> Result<(), &'static str> {
    match handle {
        X::A(_) if *used.get_or_insert(handle) == handle => Ok(()),
        X::A(_) => Err("a second"),
        _ => Err("no handle of a"),
    }
}

fn ones(bits: u32) -> u64 {
    if bits >= 64 { u64::MAX } else { (1 << bits) - 1 }
}

fn signed(bits: u32, x: u64) -> i64 {
    if bits >= 64 { x as i64 } else { ((x << (64 - bits)) as i64) >> (64 - bits) }
}

impl Module {
    /// Threads in a group of the compute program.
    pub(crate) fn group_threads(&self) -> Option<u32> {
        self.group_size().map(|size| size.iter().product())
    }

    /// The compute program's group, from its entry point's properties (tag 4).
    fn group_size(&self) -> Option<[u32; 3]> {
        let node = |md: super::Md| match &self.mds[md.0 as usize] {
            super::MdDef::Node(of) => Some(of),
            _ => None,
        };
        let number = |md: super::Md| match self.mds[md.0 as usize] {
            super::MdDef::Value(_, v) => self.int_value(v),
            _ => None,
        };
        let entry = node(*self.named.iter().find(|n| n.0 == "dx.entryPoints")?.1.first()?)?;
        let properties = node((*entry.get(4)?)?)?;
        let at = properties.chunks(2).find(|pair| pair[0].and_then(number) == Some(4))?;
        let sizes = node((*at.get(1)?)?)?;
        let sizes: Vec<u32> = sizes.iter().map(|&n| n.and_then(number).and_then(|n| u32::try_from(n).ok())).collect::<Option<_>>()?;
        sizes.try_into().ok()
    }
}

impl Module {
    /// The conditional branches: the block each closes and its condition.
    pub(crate) fn branches(&self) -> Vec<(usize, V)> {
        let closes = |(b, block): (usize, &super::Block)| match block.term {
            Some(super::Term::CondBr(c, ..)) => Some((b, c)),
            _ => None,
        };
        self.blocks.iter().enumerate().filter_map(closes).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, Md, Term, Ty, pred};
    use super::*;

    /// A compute program of `size` threads whose one block so far has the thread's number.
    struct Kit {
        m: Module,
        b: usize,
        thread: V,
        i32t: Ty,
    }

    impl Kit {
        fn new(size: [u32; 3]) -> Self {
            let mut m = Module::default();
            let (i32t, void) = (m.int(32), m.void());
            let main = m.func_ty(void, vec![]);
            m.ptr(main);
            m.function("main", main, None, true);
            let b = m.new_block();
            let mut k = Kit { m, b, thread: V::Const(0), i32t };
            let number = |k: &mut Kit, n: u32| -> Option<Md> {
                let n = k.m.i32(n);
                Some(k.m.md_value(n))
            };
            let sizes: Vec<_> = size.into_iter().map(|n| number(&mut k, n)).collect();
            let tag = number(&mut k, 4);
            let sizes = k.m.md_node(sizes);
            let properties = k.m.md_node(vec![tag, Some(sizes)]);
            let entry = k.m.md_node(vec![None, None, None, None, Some(properties)]);
            k.m.named_md("dx.entryPoints", vec![entry]);
            k.thread = k.op(b, "flattenedThreadIdInGroup.i32", i32t, 96, &[]);
            k
        }

        fn op(&mut self, block: usize, name: &str, ret: Ty, opcode: u32, args: &[V]) -> V {
            let mut params = vec![self.i32t];
            params.extend(args.iter().map(|&a| self.m.type_of(a)));
            let ty = self.m.func_ty(ret, params);
            self.m.ptr(ty);
            let f = self.m.function(&format!("dx.op.{name}"), ty, Some(Attr::NoUnwind), false);
            let mut all = vec![self.m.i32(opcode)];
            all.extend(args);
            self.m.call(block, f, all)
        }

        /// `x` to the thread's dword of the buffer of heap index `buffer`.
        fn store(&mut self, block: usize, buffer: u32, x: V) {
            let (void, i1) = (self.m.void(), self.m.int(1));
            let handles = self.m.int(64);
            let (n, no, two) = (self.m.i32(buffer), self.m.bool(false), self.m.i32(2));
            let h = self.op(block, "createHandleFromHeap", handles, 218, &[n, no, no]);
            let at = self.m.bin(block, Bin::Shl, self.thread, two);
            let (u, mask, align) = (self.m.undef(self.i32t), self.m.i8(1), self.m.i32(4));
            let x = if self.m.type_of(x) == i1 { self.m.cast(block, super::super::Cast::ZExt, x, self.i32t) } else { x };
            self.op(block, "rawBufferStore.i32", void, 140, &[h, at, u, x, u, u, u, mask, align]);
        }

        fn barrier(&mut self, block: usize) {
            let (void, kind) = (self.m.void(), self.m.i32(9));
            self.op(block, "barrier", void, 80, &[kind]);
        }

        fn run(&self, threads: u32) -> Result<Ran, String> {
            let order: Vec<u32> = (0..threads.div_ceil(32)).rev().collect();
            self.m.run_lanes(&Run { threads, constants: &[], out: threads as usize, memory: None, order: &order })
        }
    }

    fn refused(k: &Kit, threads: u32, what: &str) {
        match k.run(threads) {
            Err(e) => assert!(e.contains(what), "{e}"),
            Ok(_) => panic!("ran: {what}"),
        }
    }

    /// Lane 0 has -1, the others 1: -1 is the least of them as a signed number, and 1 as an
    /// unsigned one. Also in a wave of one lane, and by the width of the number.
    #[test]
    fn a_wave_min_and_max_are_signed_where_they_say_so() {
        for threads in [1, 33, 64] {
            let run = |op: u8, unsigned: u8, bits: u32| {
                let mut k = Kit::new([threads, 1, 1]);
                let (b, zero) = (k.b, k.m.i32(0));
                let lane = k.op(b, "waveGetLaneIndex", k.i32t, 111, &[]);
                let first = k.m.cmp(b, pred::EQ, lane, zero);
                let ty = k.m.int(bits);
                let (minus, one) = (k.m.int_const(ty, -1), k.m.int_const(ty, 1));
                let x = k.m.select(b, first, minus, one);
                let (op, unsigned) = (k.m.i8(op), k.m.i8(unsigned));
                let r = k.op(b, &format!("waveActiveOp.i{bits}"), ty, 119, &[x, op, unsigned]);
                let r = if bits < 32 { k.m.cast(b, super::super::Cast::SExt, r, k.i32t) } else { r };
                k.store(b, 0, r);
                k.m.terminate(b, Term::Ret);
                k.run(threads).unwrap().out
            };
            // (what the waves have: -1 and 1s, or -1 alone)
            let many = |t: u32| t / 32 * 32 + 1 < threads;
            let want = |alone: u32, with_ones: u32| (0..threads).map(|t| if many(t) { with_ones } else { alone }).collect::<Vec<_>>();
            for bits in [16, 32] {
                assert_eq!(run(2, 0, bits), want(u32::MAX, u32::MAX), "signed min of i{bits}, {threads} threads");
                assert_eq!(run(3, 0, bits), want(u32::MAX, 1), "signed max of i{bits}");
                assert_eq!(run(2, 1, bits), want(u32::MAX, 1), "unsigned min of i{bits}");
                assert_eq!(run(3, 1, bits), want(u32::MAX, u32::MAX), "unsigned max of i{bits}");
            }
        }
    }

    #[test]
    fn a_wave_operation_on_floats_is_refused() {
        for (name, opcode) in [("waveActiveOp.f32", 119), ("wavePrefixOp.f32", 121)] {
            let mut k = Kit::new([2, 1, 1]);
            let b = k.b;
            let (x, zero) = (k.m.f32(1.0f32.to_bits()), k.m.i8(0));
            let ty = k.m.type_of(x);
            k.op(b, name, ty, opcode, &[x, zero, zero]);
            k.m.terminate(b, Term::Ret);
            refused(&k, 2, "is not run here");
        }
    }

    /// The threads the condition holds for take one block, the others the other, then all end.
    fn parted(threads: u32, by: impl Fn(&mut Kit) -> V, block: impl Fn(&mut Kit, usize, bool)) -> Kit {
        let mut k = Kit::new([threads, 1, 1]);
        let (b, yes, no, end) = (k.b, k.m.new_block(), k.m.new_block(), k.m.new_block());
        let when = by(&mut k);
        k.m.terminate(b, Term::CondBr(when, yes, no));
        for (at, which) in [(yes, true), (no, false)] {
            block(&mut k, at, which);
            k.m.terminate(at, Term::Br(end));
        }
        let x = k.thread;
        k.store(end, 0, x);
        k.m.terminate(end, Term::Ret);
        k
    }

    fn lower_wave(k: &mut Kit) -> V {
        let (b, t, n) = (k.b, k.thread, k.m.i32(32));
        k.m.cmp(b, pred::IULT, t, n)
    }

    fn lower_lanes(k: &mut Kit) -> V {
        let (b, n) = (k.b, k.m.i32(16));
        let lane = k.op(b, "waveGetLaneIndex", k.i32t, 111, &[]);
        k.m.cmp(b, pred::IULT, lane, n)
    }

    /// Two waves at two barriers, and lanes of a wave at two: neither lets the other go.
    #[test]
    fn a_meeting_at_two_barriers_is_refused() {
        for by in [lower_wave, lower_lanes] {
            refused(&parted(64, by, |k, at, _| k.barrier(at)), 64, "not every thread");
        }
    }

    /// One wave, or some lanes of each, go past the barrier without it.
    #[test]
    fn a_meeting_some_threads_do_not_come_to_is_refused() {
        for by in [lower_wave, lower_lanes] {
            for side in [true, false] {
                let k = parted(64, by, |k, at, which| if which == side { k.barrier(at) });
                refused(&k, 64, "not every thread");
            }
        }
    }

    /// Both waves at the one barrier behind where they parted: what each stored before is there
    /// for the other after, in either order.
    #[test]
    fn a_meeting_every_thread_comes_to_goes_on() {
        let mut k = parted(64, lower_wave, |_, _, _| {});
        let end = k.m.blocks.len() - 1;
        k.m.blocks[end].body.clear();
        let (five, one) = (k.m.i32(5), k.m.i32(1));
        let arr = k.m.array(2, k.i32t);
        let lds = k.m.global("lds", arr, 3);
        let half = k.m.bin(end, Bin::LShr, k.thread, five);
        let mine = k.m.element(end, lds, half);
        k.m.store(end, mine, half);
        k.barrier(end);
        let other = k.m.bin(end, Bin::Xor, half, one);
        let theirs = k.m.element(end, lds, other);
        let x = k.m.load(end, theirs);
        k.store(end, 0, x);
        assert_eq!(k.run(64).unwrap().out, [vec![1; 32], vec![0; 32]].concat());
    }

    #[test]
    fn what_it_does_not_model_is_refused() {
        let plain = |size: [u32; 3]| {
            let mut k = Kit::new(size);
            let (b, x) = (k.b, k.thread);
            k.store(b, 0, x);
            k
        };
        let ended = |mut k: Kit| {
            let b = k.b;
            k.m.terminate(b, Term::Ret);
            k
        };
        assert_eq!(ended(plain([40, 1, 1])).run(40).unwrap().out, (0..40).collect::<Vec<_>>());
        refused(&ended(plain([40, 1, 1])), 64, "of a group of");
        refused(&ended(plain([8, 8, 1])), 64, "of a group of");
        // another stage (no group size)
        let mut k = ended(plain([40, 1, 1]));
        k.m.named.clear();
        refused(&k, 40, "not a compute program");
        // a second buffer
        let mut k = plain([4, 1, 1]);
        let (b, x) = (k.b, k.thread);
        k.store(b, 1, x);
        refused(&ended(k), 4, "a second raw buffer");
        // shared memory of something else
        let mut k = plain([4, 1, 1]);
        let i64t = k.m.int(64);
        let arr = k.m.array(2, i64t);
        k.m.global("lds", arr, 3);
        refused(&ended(k), 4, "shared memory of");
        // another global than the shared memory
        let mut k = plain([4, 1, 1]);
        let arr = k.m.array(2, k.i32t);
        let (table, zero, b) = (k.m.global("table", arr, 0), k.m.i32(0), k.b);
        let p = k.m.element(b, table, zero);
        k.m.load(b, p);
        refused(&ended(k), 4, "is not the shared memory");
        // no order of its waves
        let k = ended(plain([64, 1, 1]));
        for order in [&[0][..], &[0, 0], &[0, 1, 2]] {
            assert!(k.m.run_lanes(&Run { threads: 64, constants: &[], out: 64, memory: None, order }).is_err());
        }
        // a value nothing defined, in the buffer and in a branch
        let mut k = plain([4, 1, 1]);
        let (b, u) = (k.b, k.m.undef(k.i32t));
        k.store(b, 0, u);
        refused(&ended(k), 4, "nothing defined");
        let i1_undef = |k: &mut Kit| {
            let i1 = k.m.int(1);
            k.m.undef(i1)
        };
        refused(&parted(4, i1_undef, |_, _, _| {}), 4, "nothing defined");
    }
}
