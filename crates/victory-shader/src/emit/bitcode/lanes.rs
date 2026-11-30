//! Test code: a written compute module run on the CPU, lane by lane ([`Module::run_lanes`]), so
//! that what a translation computes can be compared with the console's on a machine without a
//! card, and two translations of one program with each other, thread by thread and instruction
//! by instruction.
//!
//! It runs what the tests' programs are lowered to: integer code, the shared memory, group
//! barriers, the wave operations, a constant buffer and one raw buffer written. Floats, loads
//! from buffers and textures are refused. Lanes that parted come together again where their
//! paths meet (a card may also keep lanes that left a loop early apart from then on, which this
//! does not show), and the host waves take turns between two barriers in the order given.
//!
//! A value nothing defined (`undef`, shared memory nothing wrote, a shift by the width) is kept
//! as such; a branch, a wave operation or a store that would read one ends the run.

use super::{Module, Op, V};

thread_local! {
    /// `Some`: the modules this thread writes are kept, as written.
    pub(crate) static WRITTEN: std::cell::RefCell<Option<Vec<Module>>> = const { std::cell::RefCell::new(None) };
}

/// The modules `f` writes on this thread.
pub(crate) fn written<R>(f: impl FnOnce() -> R) -> (R, Vec<Module>) {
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

/// What a group of threads is run with.
pub(crate) struct Run<'a> {
    /// Threads in the group, and lanes in a host wave (thread `t` is lane `t % wave` of host wave
    /// `t / wave`).
    pub threads: u32,
    pub wave: u32,
    /// The constant buffer's dwords.
    pub constants: &'a [u32],
    /// Dwords of the one buffer the program writes.
    pub out: usize,
    /// What the shared memory holds at the start (`None`: nothing defined; a card leaves there
    /// what the last program wrote).
    pub memory: Option<u32>,
    /// The host waves run in this order between two meetings (any order is one the card may take).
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
                for (to, &c) in a.iter_mut().zip(of) {
                    if let X::S(x) = self.constant_x(c) {
                        *to = x;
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

    /// Runs the function for one thread group, as a card with waves of `run.wave` lanes may: the
    /// lanes of a host wave that are in the same block take it together (the block that comes
    /// first, so lanes that parted wait for the others where they meet again), a wave operation
    /// sees those lanes, and a group barrier waits for every host wave.
    ///
    /// `Err`: an instruction it does not know, a value nothing defined that a branch, a wave
    /// operation or a store would read, or no end.
    pub(crate) fn run_lanes(&self, run: &Run) -> Result<Ran, String> {
        let places = self.places();
        let threads = run.threads as usize;
        let wave = run.wave as usize;
        let lds = self.globals.iter().find(|g| g.name == "lds").map_or(0, |g| match self.types[g.ty.0 as usize] {
            super::TypeDef::Array(n, _) => n as usize,
            _ => 0,
        });
        let mut memory: Vec<Option<u32>> = vec![run.memory; lds];
        let mut out = vec![0u32; run.out];
        let mut values: Vec<Vec<Option<X>>> = vec![vec![None; self.insts.len()]; threads];
        let mut at: Vec<Thread> = (0..threads).map(|_| Thread { block: 0, from: usize::MAX, at: 0, joined: false, met: false, done: false }).collect();
        let waves = threads.div_ceil(wave);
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
                                let v = of.iter().find(|x| x.1 == at[t].from).ok_or(format!("%{p}: no value from block {}", at[t].from))?;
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
                            && self.int_value(args[1]).is_some_and(|mode| mode & 1 != 0)
                        {
                            for &t in &here {
                                at[t].at = n;
                                at[t].met = true;
                            }
                            met = true;
                            break;
                        }
                        self.step(i, &here, wave, run, &mut values, &mut memory, &mut out)?;
                    }
                    if met {
                        waiting[w] = true;
                        break;
                    }
                    for &t in &here {
                        let to = match b.term.ok_or(format!("block {block}: no end"))? {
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
                // The meeting: every thread goes on past its barrier.
                for t in at.iter_mut().filter(|t| t.met) {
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
            V::Inst(i) => values[i as usize].ok_or(format!("%{i} read before it was made")),
            V::Const(c) => Ok(self.constant_x(c)),
            V::Global(_) => Ok(X::S(0)),
            V::Func(_) => Err("a function as a value".into()),
        }
    }

    /// Instruction `i` in the lanes `here` of one host wave (thread numbers).
    #[allow(clippy::too_many_arguments)]
    fn step(
        &self,
        i: u32,
        here: &[usize],
        wave: usize,
        run: &Run,
        values: &mut [Vec<Option<X>>],
        memory: &mut [Option<u32>],
        out: &mut [u32],
    ) -> Result<(), String> {
        let inst = &self.insts[i as usize];
        let bits = self.width(inst.ty);
        let get = |values: &[Vec<Option<X>>], t: usize, v: V| self.value(&values[t], v);
        let number = |x: X, what: &str| match x {
            X::S(x) => Ok(x),
            _ => Err(format!("%{i}: {what} nothing defined")),
        };
        if let Op::Call(f, args) = &inst.op {
            let name = self.funcs[*f as usize].name.as_str();
            let name = name.strip_prefix("dx.op.").unwrap_or(name);
            let name = name.split('.').next().unwrap_or(name);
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
                    let x = given(values, 1)?;
                    let op = number(self.value(&[], args[2])?, "an operation")?;
                    let fold = |x: &[u64]| match (name, op) {
                        (_, 0) => Ok(x.iter().fold(0u64, |a, &b| a.wrapping_add(b))),
                        ("waveActiveOp", 2) => Ok(x.iter().copied().min().unwrap_or(u64::MAX)),
                        ("waveActiveOp", 3) => Ok(x.iter().copied().max().unwrap_or(0)),
                        _ => Err(format!("%{i}: {name} {op}")),
                    };
                    let all = fold(&x)?;
                    let before: Vec<u64> = (0..x.len()).map(|n| fold(&x[..n])).collect::<Result<_, _>>()?;
                    let mask = ones(bits.unwrap_or(32));
                    set(values, &|n| X::S(if name == "waveActiveOp" { all } else { before[n] } & mask));
                }
                "createHandleFromBinding" | "createHandleFromHeap" | "annotateHandle" => set(values, &|_| X::S(0)),
                "cbufferLoadLegacy" => {
                    for &t in here {
                        let row = number(get(values, t, args[2])?, "a row")? as usize;
                        let mut a = [0u64; 4];
                        for (k, to) in a.iter_mut().enumerate() {
                            *to = u64::from(run.constants.get(4 * row + k).copied().unwrap_or(0));
                        }
                        values[t][i as usize] = Some(X::A(a));
                    }
                }
                "rawBufferStore" => {
                    for &t in here {
                        let byte = number(get(values, t, args[2])?, "a store at a place")? as usize;
                        let mask = number(get(values, t, args[8])?, "a mask")?;
                        for k in (0..4).filter(|k| mask >> k & 1 != 0) {
                            let x = number(get(values, t, args[4 + k])?, &format!("thread {t}: a store at byte {} of a value", byte + 4 * k))?;
                            *out.get_mut(byte / 4 + k).ok_or(format!("%{i}: a store past the buffer"))? = x as u32;
                        }
                        values[t][i as usize] = Some(X::S(0));
                    }
                }
                "flattenedThreadIdInGroup" => set(values, &|n| X::S(here[n] as u64)),
                "threadIdInGroup" | "threadId" => {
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
                    let bits = bits.ok_or(format!("%{i}: a float operation is not run here"))?;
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
                    let wide = self.width(self.type_of(*a)).ok_or(format!("%{i}: a float compare is not run here"))?;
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
                        (super::Cast::Bitcast | super::Cast::ZExt, x, _, _) => x,
                        (super::Cast::SExt, X::S(x), Some(from), Some(to)) => X::S(signed(from, x) as u64 & ones(to)),
                        (super::Cast::Trunc, X::S(x), _, Some(to)) => X::S(x & ones(to)),
                        _ => return Err(format!("%{i}: {op:?} is not run here")),
                    }
                }
                Op::Extract(a, n) => match v(*a)? {
                    X::A(a) => X::S(a[*n as usize]),
                    _ => X::U,
                },
                Op::Gep(_, _, index) => match v(*index.last().ok_or("an address")?)? {
                    X::S(n) => X::S(n),
                    _ => X::U,
                },
                Op::Load(p) | Op::VolatileLoad(p) => {
                    let n = number(v(*p)?, "a load at an address")? as usize;
                    memory.get(n).ok_or(format!("%{i}: a load past the shared memory"))?.map_or(X::U, |x| X::S(u64::from(x)))
                }
                Op::Store(p, x) => {
                    let n = number(v(*p)?, "a store at an address")? as usize;
                    let x = match v(*x)? {
                        X::S(x) => Some(x as u32),
                        _ => None,
                    };
                    *memory.get_mut(n).ok_or(format!("%{i}: a store past the shared memory"))? = x;
                    X::S(0)
                }
                Op::AtomicRmw(op, p, x) => {
                    let n = number(v(*p)?, "an atomic at an address")? as usize;
                    let x = number(v(*x)?, "an atomic with a value")? as u32;
                    let cell = memory.get_mut(n).ok_or(format!("%{i}: an atomic past the shared memory"))?;
                    let old = cell.ok_or(format!("%{i}: an atomic on memory nothing wrote"))?;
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
                    let cell = memory.get_mut(n).ok_or(format!("%{i}: an exchange past the shared memory"))?;
                    let old = cell.ok_or(format!("%{i}: an exchange on memory nothing wrote"))?;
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

fn ones(bits: u32) -> u64 {
    if bits >= 64 { u64::MAX } else { (1 << bits) - 1 }
}

fn signed(bits: u32, x: u64) -> i64 {
    if bits >= 64 { x as i64 } else { ((x << (64 - bits)) as i64) >> (64 - bits) }
}

impl Module {
    /// Threads in a group of the compute program, from its entry point's properties (tag 4).
    pub(crate) fn group_threads(&self) -> Option<u32> {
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
        sizes.iter().map(|&n| n.and_then(number)).try_fold(1u32, |all, n| Some(all * n? as u32))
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
