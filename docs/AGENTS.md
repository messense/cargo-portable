# Documentation agent guidance

Follow these rules when adding or editing pages under `docs/`. They extend the repository root [`AGENTS.md`](../AGENTS.md).

## Diátaxis structure

Every page belongs to one Diátaxis quadrant. Do not mix modes on one page; split content and link between pages instead.

- **Tutorials** (`docs/getting-started/first-steps.md`): learning by doing. State what the reader will build, start from a controlled clean project, follow one branch-free path, and show expected output at every step. Keep explanation to one clause plus a link.
- **How-to guides** (`docs/getting-started/installation.md`, `docs/guides/`, `docs/integrations/`): steps to solve a concrete task. Name pages and headings after the user's goal, assume basic competence, and give direct actions. Link to `docs/reference/` instead of repeating CLI flag tables, host matrices, or pinned asset URLs.
- **Reference** (`docs/reference/`): dry, complete, declarative facts for lookup. Mirror the tool's structure (`cli.md` follows `cargo portable --help`), document JSON output schemas with field tables, and keep how-to recipes out of reference pages. Reference must never defer to a guide for authoritative specifications.
- **Explanation** (`docs/explanation/`): conceptual background, design tradeoffs, and limits. Consolidate recurring mental models and caveats here instead of repeating them across guides.
- **Development and testing** (`docs/development/`): maintainer runbooks and test suites. Keep each page focused on one mode (usually a concrete procedure).

## Writing style

- Write in plain present tense and active voice, addressing the reader as "you".
- Write procedures as direct commands. Put the condition or warning before the step it guards.
- Keep one idea per sentence and one instruction per step. Split sentences that carry two thoughts.
- Use real command, flag, env var, and file names. Verify flags, defaults, and JSON schemas against `crates/` instead of guessing.
- Use sentence case for headings, one H1 per page, and no skipped heading levels.
- Introduce lists with a complete sentence. Use numbered lists for ordered sequences and bullets for unordered items.
- Use periods or commas instead of em dashes, en dashes, or mid-sentence connector colons.
- Cut filler and AI phrasing: avoid "simply", "easy", "quickly", "please", "utilize", "leverage", "additionally", "crucial", "enhance", "landscape", "serves as", "not just X, but Y", trailing filler `-ing` clauses, and decorative emojis.

## Zensical site rules

- Use Zensical admonition blocks (`!!! note`, `!!! warning`), not GitHub-only `> [!NOTE]` or `> [!WARNING]` alerts.
- Add YAML frontmatter with a bundled Lucide `icon` (for example `icon: lucide/terminal`) to every published page so navigation icons stay consistent.
- Keep every published page in `zensical.toml` `nav` and `docs/index.md`. Update `README.md` when adding or renaming top-level pages.
- Prefer keeping existing file paths stable so external links do not break.
- `docs/AGENTS.md` and `docs/CLAUDE.md` are excluded from the site build via `exclude_docs` in `zensical.toml`.

## Verification

Before committing docs changes, run a strict Zensical build and verify links and rendered HTML:

```sh
python -m zensical build --clean --strict
# Or with uv using the Python version from netlify.toml:
uv run --python 3.12 --with zensical==0.1.6 zensical build --clean --strict
```

Confirm no broken links or anchors exist and that any new admonitions or tables render as expected in `site/`.
