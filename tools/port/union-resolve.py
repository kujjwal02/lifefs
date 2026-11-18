#!/usr/bin/env python3
"""Resolve additive conflicts by keeping ours, then theirs.

Usage: union-resolve.py <file> [joiner]. The joiner goes between the two sides; it repeats the
shared closing lines that follow the conflict (for example "  },\n  {\n"), which git counts once.
A block whose first side is entirely nested inside the second (plain line list) needs no joiner.
"""
import re, sys
path = sys.argv[1]
joiner = sys.argv[2].encode().decode("unicode_escape") if len(sys.argv) > 2 else ""
text = open(path).read()
text = re.sub(r"<<<<<<< [^\n]*\n(.*?)(?:\|\|\|\|\|\|\| [^\n]*\n.*?)?=======\n(.*?)>>>>>>> [^\n]*\n",
              lambda m: m.group(1) + joiner + m.group(2), text, flags=re.S)
open(path, "w").write(text)
