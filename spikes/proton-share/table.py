#!/usr/bin/env python3
"""table.py <in.spvasm> <out.spvasm>: a local array that only gets constants, each at a constant place, once, becomes a
constant table: the stores go and the variable starts with the values. What a shader compiler should have done itself."""
import re, sys

lines = open(sys.argv[1]).read().split("\n")
consts = {m[1]: m[2] for l in lines if (m := re.match(r"\s*(%\S+) = OpConstant %uint (\d+)\s*$", l))}
constants = {m[1] for l in lines if (m := re.match(r"\s*(%\S+) = OpConstant\S* ", l))}
arrays = {m[1]: (m[2], int(consts[m[3]])) for l in lines if (m := re.match(r"\s*(%\S+) = OpTypeArray (%\S+) (%\S+)\s*$", l)) and m[3] in consts}
pointers = {m[1]: m[2] for l in lines if (m := re.match(r"\s*(%\S+) = OpTypePointer Function (%\S+)\s*$", l)) and m[2] in arrays}
head, done = [], 0
for i, l in enumerate(lines):
    m = re.match(r"(\s*)(%\S+) = OpVariable (%\S+) Function\s*$", l)
    if not m or m[3] not in pointers: continue
    var, array = m[2], pointers[m[3]]
    element, size = arrays[array]
    chains, values, drop, ok = {}, {}, [], True
    for j, k in enumerate(lines):
        if c := re.match(rf"\s*(%\S+) = Op(?:InBounds)?AccessChain %\S+ {re.escape(var)} (%\S+)\s*$", k): chains[c[1]] = (j, c[2])
        elif re.search(rf"{re.escape(var)}(?!\w)", k) and j != i and "OpName" not in k: ok = False
    for j, k in enumerate(lines):
        s = re.match(r"\s*OpStore (%\S+) (%\S+)", k)
        if s and s[1] in chains:
            at = chains[s[1]][1]
            if at not in consts or s[2] not in constants or int(consts[at]) in values: ok = False; break
            values[int(consts[at])] = s[2]; drop += [j, chains[s[1]][0]]
    if not ok or len(values) != size: print("kept", var, size, len(values)); continue
    head.append(f"%table{done} = OpConstantComposite {array} " + " ".join(values[n] for n in range(size)))
    lines[i] = f"{var} = OpVariable {m[3]} Function %table{done}"
    for j in drop: lines[j] = ""
    done += 1
first = next(i for i, l in enumerate(lines) if "= OpFunction " in l)
lines[first:first] = head
open(sys.argv[2], "w").write("\n".join(lines))
print(sys.argv[1], done, "tables")
