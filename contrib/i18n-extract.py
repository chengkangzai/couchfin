#!/usr/bin/env python3
"""Collects Couchfin's interface sentences into lang/couchfin.pot and merges them into every
lang/<locale>/LC_MESSAGES/couchfin.po, keeping the translations already there.

Finds: tr("…"), trf("…", …) and n_!("…") in src/**/*.rs; @tr("…") in ui/*.slint; T("…"),
TF("…", …) and N_("…") in assets/couchfin.lua.

    python3 contrib/i18n-extract.py          # update the files
    python3 contrib/i18n-extract.py --check  # exit 1 if they are out of date (for CI)
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
STR = r'"((?:[^"\\]|\\.)*)"'
SOURCES = [
    ("src", "**/*.rs", re.compile(r'(?<![A-Za-z0-9_])(?:tr|trf|n_!)\(\s*' + STR, re.S)),
    ("ui", "**/*.slint", re.compile(r'@tr\(\s*' + STR, re.S)),
    ("assets", "*.lua", re.compile(r'(?<![A-Za-z0-9_.:])(?:T|TF|N_)\(\s*' + STR, re.S)),
]


def unescape(s, rust):
    if rust:
        s = re.sub(r'\\\n\s*', '', s)  # a Rust string continued on the next line
    out, i = [], 0
    while i < len(s):
        c = s[i]
        if c == '\\' and i + 1 < len(s):
            n = s[i + 1]
            out.append({'n': '\n', 't': '\t', '"': '"', '\\': '\\'}.get(n, '\\' + n))
            i += 2
        else:
            out.append(c)
            i += 1
    return ''.join(out)


def po_quote(s):
    return '"' + s.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n').replace('\t', '\\t') + '"'


def collect():
    found = {}  # msgid -> set of files, in first-seen order
    for folder, pattern, rx in SOURCES:
        for path in sorted((ROOT / folder).glob(pattern)):
            text = path.read_text(encoding='utf-8')
            rel = path.relative_to(ROOT).as_posix()
            # leave tests out: their strings are never shown
            m = re.search(r'#\[cfg\(test\)\]\s*mod tests', text) if path.suffix == '.rs' else None
            if m:
                text = text[:m.start()]
            for m in rx.finditer(text):
                msgid = unescape(m.group(1), path.suffix == '.rs')
                if msgid.strip():
                    found.setdefault(msgid, [])
                    if rel not in found[msgid]:
                        found[msgid].append(rel)
    return found


def parse_po(text):
    """msgid -> (msgstr, fuzzy)"""
    entries, cur, fuzzy, field = {}, None, False, None
    def flush():
        nonlocal cur, fuzzy
        if cur and cur.get('id'):
            entries[cur['id']] = (cur.get('str', ''), fuzzy)
        cur, fuzzy = None, False
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith('#'):
            if cur and 'str' in cur:
                flush()
            if line.startswith('#,') and 'fuzzy' in line:
                fuzzy = True
            continue
        if line.startswith('msgid '):
            if cur and 'str' in cur:
                flush()
            cur, field = {'id': unescape(line[6:].strip()[1:-1], False)}, 'id'
        elif line.startswith('msgstr '):
            cur['str'], field = unescape(line[7:].strip()[1:-1], False), 'str'
        elif line.startswith('"') and cur is not None:
            cur[field] = cur.get(field, '') + unescape(line[1:-1], False)
    if cur and 'str' in cur:
        flush()
    return entries


HEADER = '''msgid ""
msgstr ""
"Project-Id-Version: couchfin\\n"
"Language: {lang}\\n"
"MIME-Version: 1.0\\n"
"Content-Type: text/plain; charset=UTF-8\\n"
"Content-Transfer-Encoding: 8bit\\n"
'''


def render(found, lang, old):
    out = [HEADER.format(lang=lang)]
    for msgid, files in found.items():
        tr, fuzzy = old.get(msgid, ('', False))
        lines = ['#: ' + ' '.join(files)]
        if fuzzy:
            lines.append('#, fuzzy')
        lines.append('msgid ' + po_quote(msgid))
        lines.append('msgstr ' + po_quote(tr))
        out.append('\n'.join(lines) + '\n')
    return '\n'.join(out)


def main():
    check = '--check' in sys.argv
    found = collect()
    stale = []
    targets = [(ROOT / 'lang' / 'couchfin.pot', '', {})]
    for po in sorted((ROOT / 'lang').glob('*/LC_MESSAGES/couchfin.po')):
        targets.append((po, po.parts[-3], parse_po(po.read_text(encoding='utf-8'))))
    for path, lang, old in targets:
        new = render(found, lang, old)
        if not path.exists() or path.read_text(encoding='utf-8') != new:
            stale.append(path.relative_to(ROOT).as_posix())
            if not check:
                path.write_text(new, encoding='utf-8')
        if old:
            done = sum(1 for m in found if old.get(m, ('', False))[0] and not old[m][1])
            print(f'{lang}: {done}/{len(found)} translated')
    if check and stale:
        print('out of date (run python3 contrib/i18n-extract.py):', ', '.join(stale))
        sys.exit(1)
    print(f'{len(found)} sentences')


if __name__ == '__main__':
    main()
