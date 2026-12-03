# Top-level modules of cadrs_app (src/*.rs and src/*/), the `crate::<m>` references between them
# (also inside `use crate::{a, b::c}` lists), lines per module, the strongly connected components,
# and what lies below the largest one (modules it uses that don't use it back, transitively).
import os, re, sys
sys.setrecursionlimit(10000)
mods = {}
for e in os.listdir('.'):
    if e.endswith('.rs') and e != 'lib.rs': mods.setdefault(e[:-3], []).append(e)
    elif os.path.isdir(e):
        mods.setdefault(e, [])
        for r, _, fs in os.walk(e):
            mods[e] += [os.path.join(r, f) for f in fs if f.endswith('.rs')]
text = {m: ''.join(open(f).read() for f in fs) for m, fs in mods.items()}
lines = {m: t.count('\n') for m, t in text.items()}
def refs(t):
    out = set(re.findall(r'crate::([a-z_0-9]+)', t))
    for block in re.findall(r'crate::\{([^}]*(?:\{[^}]*\}[^}]*)*)\}', t, re.S):
        out |= set(re.findall(r'(?:^|,|\{)\s*([a-z_0-9]+)', block))
    return out
g = {m: {r for r in refs(t) if r in mods and r != m} for m, t in text.items()}
idx, low, st, on, comps, n = {}, {}, [], set(), [], [0]
def sc(v):
    idx[v] = low[v] = n[0]; n[0] += 1; st.append(v); on.add(v)
    for w in g[v]:
        if w not in idx: sc(w); low[v] = min(low[v], low[w])
        elif w in on: low[v] = min(low[v], idx[w])
    if low[v] == idx[v]:
        c = []
        while True:
            w = st.pop(); on.discard(w); c.append(w)
            if w == v: break
        comps.append(c)
for v in g:
    if v not in idx: sc(v)
comps.sort(key=lambda c: -sum(lines[m] for m in c))
big = set(comps[0])
total = sum(lines.values())
print(f"modules {len(mods)}, lines {total}")
print(f"largest cycle: {len(big)} modules, {sum(lines[m] for m in big)} lines")
below = set()
def down(m):
    for w in g[m]:
        if w not in big and w not in below: below.add(w); down(w)
for m in big: down(m)
print(f"below it: {len(below)} modules, {sum(lines[m] for m in below)} lines:", ' '.join(sorted(below, key=lambda m: -lines[m])[:15]))
rest = set(mods) - big - below
print(f"neither (above or apart): {len(rest)} modules, {sum(lines[m] for m in rest)} lines:", ' '.join(sorted(rest, key=lambda m: -lines[m])[:15]))
