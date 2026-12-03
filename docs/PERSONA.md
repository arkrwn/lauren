# Profile persona and rules files

Set `soul_file` and, optionally, `rules_file` to local Markdown paths in each
profile. In Lauren's Persona setup, enter the path rather than pasting the
document. For example, if `lauren.toml` is in `~/.config/lauren`, this layout
keeps two profiles' instructions separate:

```text
~/.config/lauren/
├── lauren.toml
└── profiles/
    ├── personal/
    │   ├── SOUL.md
    │   └── RULES.md
    └── work/
        ├── SOUL.md
        └── RULES.md
```

Use `profiles/personal/SOUL.md` and `profiles/personal/RULES.md` for the personal
profile. The equivalent profile settings are:

```toml
[profiles.personal]
provider = "local"
model = "your-model"
soul_file = "profiles/personal/SOUL.md"
rules_file = "profiles/personal/RULES.md"
```

The files are trusted instructions for that profile. Do not place credentials,
customer records, secrets, or anything that cannot be sent to its configured
model in these files. This setting does not grant tools, file access, or
permissions. A configuration change is read at startup. Restart a running
daemon after editing the documents.

Each file must be nonempty UTF-8 Markdown (up to 16 KiB) with a `.md` or
`.markdown` extension. Paths must be relative to the directory containing
`lauren.toml`. Lauren rejects absolute paths, parent traversal, symbolic links
in the selected path, hard-linked files, directories, and special files.
Create an ordinary file under the settings directory rather than linking to a
shared one. An invalid configured file fails closed; Lauren does not fall back
silently to outdated inline instructions.

Existing inline `soul` and `rules` remain supported. When a file is configured,
that file takes precedence and its prose is not copied into the serialized
TOML. Previous inline text stays saved but inactive while the matching file
is selected. Removing `soul_file` restores an existing inline `soul`; a profile
without either still requires a persona. Removing `rules_file` restores its
previous inline `rules`, if any.
