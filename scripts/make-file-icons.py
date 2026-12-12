"""Regenerate crates/seek-app/ui/fileicons.js from Phosphor Icons (MIT).

    npm pack @phosphor-icons/core && tar xzf phosphor-icons-core-*.tgz
    python3 scripts/make-file-icons.py package/assets/regular crates/seek-app/ui/fileicons.js

Edit the extension table below to change which icon and colour a file type gets.
"""
import json, re, sys
src, out = sys.argv[1], sys.argv[2]
# ext -> (icon, colour family)
M = {}
def add(exts, icon, fam):
    for e in exts.split(): M[e] = [icon, fam]
add('pdf', 'file-pdf', 'pdf')
add('doc docx docm dot dotx odt rtf pages wpd', 'file-doc', 'doc')
add('xls xlsx xlsm xlsb ods numbers', 'file-xls', 'sheet')
add('csv tsv', 'file-csv', 'sheet')
add('ppt pptx pptm odp key', 'file-ppt', 'slide')
add('txt log nfo', 'file-txt', 'text')
add('md markdown mdx rst', 'file-md', 'text')
add('tex epub mobi azw3 djvu', 'book-open', 'doc')
add('png jpg jpeg jfif gif webp bmp ico heic heif avif tif tiff psd raw cr2 nef arw dng xcf', 'file-image', 'image')
add('svg', 'file-svg', 'image')
add('mp4 m4v mov avi mkv webm wmv ogv flv mpg mpeg 3gp', 'file-video', 'video')
add('mp3 wav m4a aac flac ogg oga opus wma aiff mid midi', 'file-audio', 'audio')
add('zip rar 7z tar gz tgz bz2 xz zst cab', 'file-zip', 'archive')
add('iso img vhd vhdx dmg', 'disc', 'archive')
add('js mjs cjs', 'file-js', 'code')
add('jsx', 'file-jsx', 'code')
add('ts mts cts', 'file-ts', 'code')
add('tsx', 'file-tsx', 'code')
add('py pyw ipynb', 'file-py', 'code')
add('rs', 'file-rs', 'code')
add('cs csx', 'file-c-sharp', 'code')
add('c h', 'file-c', 'code')
add('cpp cc cxx hpp hh hxx', 'file-cpp', 'code')
add('css scss sass less', 'file-css', 'code')
add('html htm xhtml', 'file-html', 'code')
add('sql sqlite db mdb accdb', 'database', 'data')
add('vue', 'file-vue', 'code')
add('json yaml yml toml ini cfg conf config xml plist env editorconfig props targets', 'file-ini', 'data')
add('fs vb java kt kts go rb php swift dart lua r m scala clj ex exs erl hs pl razor cshtml xaml svelte astro sln csproj fsproj vbproj gradle cmake makefile dockerfile', 'file-code', 'code')
add('sh bash zsh fish ps1 psm1 bat cmd', 'terminal', 'code')
add('exe msi msix appx appinstaller com scr', 'app-window', 'app')
add('lnk url appref-ms webloc', 'link', 'app')
add('ttf otf woff woff2 fon', 'text-aa', 'font')
add('pem crt cer key pfx p12 pub asc gpg kdbx', 'key', 'data')
add('dll sys so dylib bin dat', 'cube', 'data')
# eye-slash: the "Hidden" pill in the launcher. git-branch: a repository's `.git` result.
icons = sorted({v[0] for v in M.values()} | {'file', 'folder-simple', 'app-window', 'eye-slash', 'git-branch'})
syms = []
for n in icons:
    svg = open(f'{src}/{n}.svg').read()
    inner = re.search(r'<svg[^>]*>(.*)</svg>', svg, re.S).group(1).strip()
    syms.append(f'<symbol id="fi-{n}" viewBox="0 0 256 256">{inner}</symbol>')
sprite = '<svg xmlns="http://www.w3.org/2000/svg" style="display:none">' + ''.join(syms) + '</svg>'
js = f"""// File-type icons: Phosphor Icons (regular weight, MIT licence, https://phosphoricons.com).
// Generated: one inline SVG sprite; each row clones a tiny <svg><use></svg>, so icons cost
// no network, no image decoding and almost no DOM. Extension → [icon, colour family].
(() => {{
  const SPRITE = {json.dumps(sprite)};
  const BY_EXT = {json.dumps(M, separators=(',', ':'))};
  const NS = 'http://www.w3.org/2000/svg';
  const cache = new Map();
  function inject() {{
    if (document.getElementById('seek-icon-sprite')) return;
    const d = document.createElement('div');
    d.id = 'seek-icon-sprite';
    d.hidden = true;
    d.innerHTML = SPRITE;
    document.body.prepend(d);
  }}
  if (document.body) inject(); else document.addEventListener('DOMContentLoaded', inject);
  function build(name) {{
    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('width', '18');
    svg.setAttribute('height', '18');
    svg.setAttribute('fill', 'currentColor');
    svg.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS(NS, 'use');
    use.setAttribute('href', '#fi-' + name);
    svg.appendChild(use);
    return svg;
  }}
  function extOf(name) {{
    const i = name.lastIndexOf('.');
    return i > 0 ? name.slice(i + 1).toLowerCase() : name.toLowerCase();
  }}
  // {{ kind: 'file'|'folder'|'app', name }} → {{ icon, family }}
  function lookup(kind, name) {{
    if (kind === 'folder') return {{ icon: 'folder-simple', family: 'folder' }};
    if (kind === 'app') return {{ icon: 'app-window', family: 'app' }};
    const hit = BY_EXT[extOf(name || '')];
    return hit ? {{ icon: hit[0], family: hit[1] }} : {{ icon: 'file', family: 'other' }};
  }}
  // A fresh <svg> for a sprite icon by name (cloned from a per-icon template).
  function icon(name) {{
    let t = cache.get(name);
    if (!t) cache.set(name, (t = build(name)));
    return t.cloneNode(true);
  }}
  // A fresh <svg> for this item.
  const svgFor = (kind, name) => icon(lookup(kind, name).icon);
  window.SeekIcons = {{ lookup, svgFor, icon }};
}})();
"""
open(out, 'w').write(js)
print(len(icons), 'icons,', len(js), 'bytes')
