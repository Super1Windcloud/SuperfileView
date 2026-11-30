#!/usr/bin/env python3
"""Compile shared format declarations and check their independent consumers."""
import argparse
import json
from pathlib import Path
import plistlib
import re
import sys
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / 'assets/format-catalog.json'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def quote(value):
    return json.dumps(value, ensure_ascii=False)


def strings(values):
    return '[' + ', '.join(map(quote, values)) + ']'


def effective_icon(suffix, icons):
    while True:
        if suffix in icons['extensions']:
            return icons['extensions'][suffix]
        if '.' not in suffix:
            return dict(dark=icons['default'], light=icons['default'])
        suffix = suffix.split('.', 1)[1]


def read_catalog():
    data = json.loads(CATALOG.read_text(encoding='utf-8'))
    require(data['version'] == 1, 'Unsupported format catalog version')
    known = set()
    for name, rule in data['sets'].items():
        require(re.fullmatch('[A-Z][A-Za-z0-9]*', name), f'Invalid set: {name}')
        require(rule.get('match', 'extension') in ('extension', 'filename-suffix'), f'Invalid matching mode: {name}')
        for field in ('suffixes', 'tails'):
            values = rule.get(field, [])
            require(len(values) == len(set(values)), f'Duplicate {field} in {name}')
            for value in values:
                require(value == value.lower() and re.fullmatch(r'[a-z0-9.-]+', value), f'Invalid {field}: {value}')
                require(not value.startswith('.') and not value.endswith('.'), f'Invalid suffix boundary: {value}')
        known.update(rule['suffixes'])
    languages = {}
    for language, suffixes in data['languages'].items():
        require(re.fullmatch('[a-z]+', language), f'Invalid language: {language}')
        for suffix in suffixes:
            require(suffix not in languages and re.fullmatch('[a-z0-9-]+', suffix), f'Duplicate or invalid language suffix: {suffix}')
            languages[suffix] = language
    known.update(languages)
    identifiers = []
    for provider in data['providers']:
        identifier = provider['id']
        require(re.fullmatch('[a-z][a-z0-9-]*', identifier), f'Invalid provider: {identifier}')
        require(identifier not in identifiers, f'Duplicate provider: {identifier}')
        identifiers.append(identifier)
        require(provider['probe'] in ('none', 'required', 'any-file'), f'Invalid probe: {identifier}')
        require(all(name in data['sets'] for name in provider['sets']), f'Unknown set in {identifier}')
        require(provider['sets'] or provider['probe'] == 'any-file', f'Unreachable provider: {identifier}')
        candidates = {suffix for name in provider['sets'] for suffix in data['sets'][name]['suffixes']}
        require(set(provider.get('exclude', [])) <= candidates, f'Unknown exclusion in {identifier}')
    require(identifiers.index('book') < identifiers.index('archive'), 'Book containers must precede archives')
    # Rust retains executable function pointers; the catalog owns declaration order.
    registry = (ROOT / 'crates/superfile-services/src/documents/registry.rs').read_text(encoding='utf-8')
    require(re.findall(r'\bid:\s*"([^"]*)"', registry) == identifiers, 'Provider IDs/order differ from services registry')
    bundle_extensions = set()
    for group in data['bundle_types']:
        values = [suffix.lower() for suffix in group['CFBundleTypeExtensions']]
        require(len(values) == len(set(values)), 'Duplicate bundle extension')
        require(not bundle_extensions.intersection(values), 'Extension declared in multiple bundle types')
        bundle_extensions.update(values)
    for suffix in bundle_extensions:
        sidecar = any(suffix.endswith(tail) for tail in data['sets']['Sqlite']['tails'])
        require(suffix in known or sidecar, f'Bundle extension has no reading declaration: {suffix}')
    missing = {suffix.rsplit('.', 1)[-1] for suffix in known} - bundle_extensions
    require(not missing, 'Missing macOS/Windows registration: ' + ', '.join(sorted(missing)))
    known.update(bundle_extensions)
    linux = data['linux_mime_types']
    covered = set()
    for mime, suffixes in linux.items():
        require(re.fullmatch(r'[\w.+-]+/[\w.+-]+', mime), f'Invalid MIME type: {mime}')
        require(len(suffixes) == len(set(suffixes)), f'Duplicate suffix for {mime}')
        covered.update(suffixes)
    exceptions = {s for values in data['linux_content_only'].values() for s in values}
    require(not covered.intersection(exceptions), 'Redundant Linux association exception')
    require(covered | exceptions == known, 'Update Linux MIME coverage for: ' +
            ', '.join(sorted(known ^ (covered | exceptions))))
    for mime, (description, parent, suffixes) in data['linux_mime_globs'].items():
        require(description and suffixes and set(suffixes) <= set(linux.get(mime, ())),
                f'Linux MIME glob without a matching handler: {mime}')
        require(not parent or parent in linux, f'Unknown parent MIME type: {parent}')
    require(data['linux_magic_prefixes'].keys() <= data['linux_mime_globs'].keys(),
            'MIME magic references an undefined type')
    grouped = set()
    for group in data['associations']:
        require(group['name'] and group['extensions'], 'Empty association group')
        for suffix in group['extensions']:
            lower = suffix.lower()
            require(lower in bundle_extensions, f'Association missing bundle registration: {suffix}')
            require(lower not in grouped, f'Duplicate association: {suffix}')
            grouped.add(lower)
    icons = json.loads((ROOT / 'assets/file-icons/manifest.json').read_text(encoding='utf-8'))
    missing = known - icons['extensions'].keys()
    require(set(data['icon_fallbacks']) == missing, 'Update explicit icon_fallbacks for: ' + ', '.join(sorted(set(data['icon_fallbacks']) ^ missing)))
    for suffix, expected in data['icon_fallbacks'].items():
        require(expected == effective_icon(suffix, icons), f'Icon fallback changed: {suffix}')
    # Cross-check the actual table consumed by GPUI, not just the icon manifest.
    icon_source = (ROOT / 'crates/superfile-app/src/views/file_icons_data.rs').read_text(encoding='utf-8').split('static EXTENSIONS:')[1]
    actual = {name: dict(dark=dark, light=light) for name, dark, light in re.findall(r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,?\s*\)', icon_source)}
    require(actual == icons['extensions'], 'Icon manifest and runtime extension table differ')
    for suffix in known:
        for icon in effective_icon(suffix, icons).values():
            require(icon in icons['icons'] and (ROOT / f'assets/file-icons/{icon}.png').is_file(), f'Missing icon asset: {icon}')
    return data, languages, known, icons


def generated(data, languages, known, icons):
    rust = ['// Generated by scripts/generate-format-catalog.py; do not edit.', '#[derive(Clone, Copy, Debug, PartialEq, Eq)]', 'pub enum FormatSet {']
    rust.extend('    ' + name + ',' for name in data['sets'])
    rust.extend(['}', '', 'impl FormatSet {', '    fn rule(self) -> FormatRule {', '        match self {'])
    for name, rule in data['sets'].items():
        rust.extend([
            f'            Self::{name} => FormatRule {{',
            '                #[rustfmt::skip]',
            '                suffixes: &' + strings(rule['suffixes']) + ',',
            '                #[rustfmt::skip]',
            '                tails: &' + strings(rule.get('tails', [])) + ',',
            '                filename_suffix: ' + str(rule.get('match') == 'filename-suffix').lower() + ',',
            '            },',
        ])
    rust.extend(['        }', '    }', '}', '', '#[rustfmt::skip]', 'static LANGUAGES: &[(&str, &str)] = &['])
    rust.extend(f'    ({quote(suffix)}, {quote(language)}),' for suffix, language in sorted(languages.items()))
    rust.extend(['];', '', '#[rustfmt::skip]', 'pub const CATALOG_SUFFIXES: &[&str] = &['])
    rust.extend(f'    {quote(suffix)},' for suffix in sorted(known))
    rust.extend(['];', ''])
    extensions = sorted({ext.lower() for group in data['bundle_types'] for ext in group['CFBundleTypeExtensions']})
    rust.extend(['#[rustfmt::skip]', 'pub const WINDOWS_ASSOCIATION_SUFFIXES: &[&str] = &['])
    for start in range(0, len(extensions), 8):
        rust.append('    ' + ', '.join(map(quote, extensions[start:start + 8])) + ',')
    rust.extend(['];', ''])
    outputs = {'crates/superfile-core/src/formats_data.rs': '\n'.join(rust)}
    registrations = ['; Generated by scripts/generate-format-catalog.py.', '!macro SuperfileExtensions operation']
    registrations.extend(f'  !insertmacro ${{operation}} ".{ext}"' for ext in extensions)
    registrations.extend(['!macroend', ''])
    outputs['scripts/package/windows/extensions.nsh'] = '\n'.join(registrations)
    desktop_name = 'assets/linux/superfile.desktop'
    desktop = (ROOT / desktop_name).read_text(encoding='utf-8')
    mime_line = 'MimeType=' + ';'.join(sorted(data['linux_mime_types'])) + ';x-scheme-handler/superfile;'
    require(len(re.findall(r'^MimeType=', desktop, re.M)) == 1, 'Expected one desktop MIME list')
    outputs[desktop_name] = re.sub(r'^MimeType=.*$', mime_line, desktop, flags=re.M)
    mime_info = ET.Element('mime-info', xmlns='http://www.freedesktop.org/standards/shared-mime-info')
    for mime, (description, parent, suffixes) in sorted(data['linux_mime_globs'].items()):
        node = ET.SubElement(mime_info, 'mime-type', type=mime)
        ET.SubElement(node, 'comment').text = description
        if parent:
            ET.SubElement(node, 'sub-class-of', type=parent)
        if mime in data['linux_magic_prefixes']:
            magic = ET.SubElement(node, 'magic', priority='80')
            ET.SubElement(magic, 'match', type='string', offset='0', value=data['linux_magic_prefixes'][mime])
        for suffix in suffixes:
            # Prefer existing distro or user glob definitions at the standard weight of 50.
            ET.SubElement(node, 'glob', pattern='*.' + suffix, weight='40')
    ET.indent(mime_info, space='  ')
    outputs['assets/linux/superfile-mime.xml'] = ET.tostring(mime_info, encoding='unicode') + '\n'
    for chinese in (False, True):
        text = ['# 格式能力目录' if chinese else '# Format capability catalog', '',
            '[English](format-catalog.md) · **简体中文**' if chinese else '**English** · [简体中文](format-catalog.zh-CN.md)', '',
            ('由 `assets/format-catalog.json` 生成。此目录声明候选路由、文本投影、高亮、关联与图标，不保证文件有效或系统解码器可用。文本、Office 字段和 SQLite 单元格使用各自的写入路径。实际权限取决于内容、来源、访问模式和读取限制。未知 UTF-8 文件仍可走普通文本路径。' if chinese else 'Generated from `assets/format-catalog.json`. Declarations cover candidate routing, text projections, highlighting, associations and icons; they do not guarantee valid content or available system codecs. Text, Office fields and SQLite cells have separate write paths. Editing depends on content, origin, access mode and reader limits. Unknown UTF-8 files retain the ordinary text path.'), '',
            ('运行 `python3 scripts/generate-format-catalog.py --write` 更新生成文件，`--check` 核对一致性。内容探测和解析规则保留在服务模块；此处列出的路由按注册顺序排列，探测未通过时继续后续候选。二进制 plist 需要文件头，原生预览需要实际文件／包，`.key` 另需 ZIP／包识别；可执行文件与 SQLite 的文件头探测也可识别未列出的扩展名。' if chinese else 'Run `python3 scripts/generate-format-catalog.py --write` to update generated files and `--check` to verify consistency. Content probes and parser rules remain in services. Routes below follow registration order; a failed probe continues to later candidates. Binary plist requires its header; native preview requires an actual file/package and `.key` additionally requires ZIP/package recognition. Executable and SQLite header probes can recognize unlisted suffixes.'), '',
            ('文件名高亮规则（Dockerfile、`.env`、点配置文件等）继续由 `language_for_path` 判断。图标有独立的文件名／路径优先级，本表表示普通 `sample.<后缀>` 的扩展名图标。缺少专属图标时的复合后缀回退或中性图标必须在目录中显式声明。' if chinese else 'Filename highlighting rules (Dockerfile, `.env`, dot-config names) remain in `language_for_path`. Icons have separate filename/path precedence; this table describes extension icons for ordinary `sample.<suffix>` names. Compound-suffix or neutral fallbacks without a dedicated icon must be explicitly declared.'), '',
            '| 后缀 | 候选提供者 | 文本投影 | 高亮 | 默认关联设置 | Bundle 声明 | 图标（暗 / 亮） |' if chinese else '| Suffix | Candidate providers | Text projections | Highlighting | Association settings | Bundle declaration | Icon (dark / light) |',
            '| --- | --- | --- | --- | --- | --- | --- |']
        groups = {suffix.lower(): group['name'] for group in data['associations'] for suffix in group['extensions']}
        bundle = {suffix.lower() for group in data['bundle_types'] for suffix in group['CFBundleTypeExtensions']}
        projections = ['Markdown', 'Html', 'ConvertedMarkup', 'TableCsv', 'TableTsv', 'TableGpx', 'TableKml', 'StructuredGraph']
        def matches(name, suffix):
            rule = data['sets'][name]
            return any(suffix == entry or suffix.endswith('.' + entry) for entry in rule['suffixes']) or any(suffix.endswith(tail) for tail in rule.get('tails', []))
        for suffix in sorted(known):
            providers = [p['id'] for p in data['providers'] if suffix not in p.get('exclude', []) and any(matches(name, suffix) for name in p['sets'])]
            projection = [name for name in projections if matches(name, suffix)]
            icon = effective_icon(suffix, icons)
            text.append(f'| `{suffix}` | {", ".join(providers) or "text / bytes"} | {", ".join(projection) or "—"} | {languages.get(suffix.rsplit(".",1)[-1], "plain")} | {groups.get(suffix, "—")} | {"✓" if suffix in bundle else "—"} | {icon["dark"]} / {icon["light"]} |')
        outputs['docs/format-catalog' + ('.zh-CN' if chinese else '') + '.md'] = '\n'.join(text) + '\n'
    return outputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write', action='store_true')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(not (args.write and args.check), 'Choose --write or --check')
    data, languages, known, icons = read_catalog()
    outputs = generated(data, languages, known, icons)
    plist_path = ROOT / 'assets/macos/Info.plist'
    plist = plistlib.loads(plist_path.read_bytes())
    if (plist['CFBundleDocumentTypes'] != data['bundle_types']
            or plist.get('UTImportedTypeDeclarations') != data['imported_types']):
        require(args.write, 'Bundle declarations differ from catalog')
        plist['CFBundleDocumentTypes'] = data['bundle_types']
        plist['UTImportedTypeDeclarations'] = data['imported_types']
        plist_path.write_bytes(plistlib.dumps(plist, sort_keys=False))
    stale = []
    for name, expected in outputs.items():
        path = ROOT / name
        if args.write:
            path.parent.mkdir(parents=True,exist_ok=True)
            path.write_text(expected, encoding='utf-8', newline='\n')
        elif not path.exists() or path.read_text(encoding='utf-8') != expected:
            stale.append(name)
    require(not stale, 'Regenerate format catalog outputs: ' + ', '.join(stale))
    print(f'Format catalog: {len(known)} suffixes, {len(data["providers"])} providers; declarations and generated consumers agree.')


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError) as error:
        sys.exit(str(error))
