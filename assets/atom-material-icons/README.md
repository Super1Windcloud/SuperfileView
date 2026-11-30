# Atom Material Icons

The default Superfile file icon theme uses Atom Material Icons 2.0.1 from
the VS Code extension. See [LICENSE](LICENSE) for the MIT notice. The package
URL and SHA-256 of the upstream VSIX are recorded in [manifest.json](manifest.json).

The manifest indexes the bundled SVGs and records filename, extension, folder,
and light-appearance associations. The 24-pixel SVGs rasterize at 48 pixels
for display at 16 logical pixels. The assets retain their upstream copyright
notices. The importer includes the icon data and omits the extension's code.

Run `python3 scripts/generate-atom-file-icons.py <path-to-vsix>` from the
repository to regenerate the files. The importer accepts the compressed
Marketplace response or the decompressed VSIX.
