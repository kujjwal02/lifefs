#!/usr/bin/env python3
"""Copy one crate from a source workspace into the trial workspace.

Usage: import_crate.py <src_ws> <dst_ws> <crate_dir> [<new_package_name>]
Renames the package, adds every inherited workspace dependency that the
destination lacks (copied as raw TOML text), and maps sibling crates to path
deps with `package = "lifefs-<name>"` so `use <name>::` keeps compiling.
"""
import re, shutil, sys, tomllib
from pathlib import Path

src_ws, dst_ws, crate = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
new_name = sys.argv[4] if len(sys.argv) > 4 else f"lifefs-{crate}"
src_dir, dst_dir = src_ws / "crates" / crate, dst_ws / "crates" / crate
if not dst_dir.exists():
    shutil.copytree(src_dir, dst_dir, ignore=shutil.ignore_patterns("target"))
manifest = dst_dir / "Cargo.toml"
text = manifest.read_text()
old_name = tomllib.loads(text)["package"]["name"]
text = re.sub(r'^name = "[^"]+"', f'name = "{new_name}"', text, count=1, flags=re.M)
manifest.write_text(text)

src_root_text = (src_ws / "Cargo.toml").read_text()
src_ws_deps = tomllib.loads(src_root_text)["workspace"]["dependencies"]
dst_root = dst_ws / "Cargo.toml"
dst_text = dst_root.read_text()
dst_deps = tomllib.loads(dst_text)["workspace"].get("dependencies", {})

def toml_value(v):
    if isinstance(v, bool): return "true" if v else "false"
    if isinstance(v, str): return '"' + v + '"'
    if isinstance(v, list): return "[" + ", ".join(toml_value(x) for x in v) + "]"
    if isinstance(v, dict): return "{ " + ", ".join(f"{k} = {toml_value(x)}" for k, x in v.items()) + " }"
    return str(v)

def dep_tables(doc):
    for key in ("dependencies", "dev-dependencies", "build-dependencies"):
        yield doc.get(key, {})
    for target in doc.get("target", {}).values():
        for key in ("dependencies", "dev-dependencies", "build-dependencies"):
            yield target.get(key, {})

inherited = {name for table in dep_tables(tomllib.loads(text)) for name, spec in table.items()
             if isinstance(spec, dict) and spec.get("workspace")}
added = []
for dep in sorted(inherited - set(dst_deps)):
    spec = src_ws_deps[dep]
    if isinstance(spec, dict) and "path" in spec:
        base = Path(spec["path"]).name
        line = f'{dep} = {{ package = "lifefs-{base}", path = "crates/{base}" }}'
    else:
        line = f"{dep} = {toml_value(spec)}"
    added.append(line)
if added:
    dst_text = dst_text.replace("[workspace.lints.rust]", "\n".join(added) + "\n\n[workspace.lints.rust]", 1)
    dst_root.write_text(dst_text)
print(f"{old_name} -> {new_name}; added workspace deps: {', '.join(a.split(' =')[0] for a in added) or 'none'}")
