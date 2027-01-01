# CLAUDE.md

Guidance for Claude Code and other coding agents working in this repository.
See [README.md](README.md) for setup and structure.

## Architecture

- **Frontend:** React 19 + TypeScript, built by Vite 8 and prerendered with
  vite-react-ssg; react-router 6, TanStack Query, GSAP + ScrollTrigger, Lenis,
  plain CSS.
- **Backend today:** Netlify Functions in `netlify/functions/` (admin and B2).
- **Backend in progress:** `server/`, Rust (axum + SQLite), meant to replace the
  functions on a shared 4 GB VPS. Keep its memory use and dependencies small.

## Run and verify

```bash
npm run dev
npm run build          # typecheck + prerender; run before calling a change done
npm run lint
npm run check:data     # after editing portfolio data or category chips
cd server && cargo test   # after `npm run build` to also try `cargo run`
```

## The traps

1. **Pages are prerendered.** Anything that differs in the browser (query
   string, date, storage) must wait until after hydration, or React reports a
   mismatch.
2. **Category slug = the key in `portfolio.images`.** A chip in
   `src/lib/categories.ts` without a matching key renders an empty grid with no
   error. `npm run check:data` catches it.
3. **Never leave content at `opacity: 0`.** It must stay visible with reduced
   motion or if animation fails; reveal through `useReveal`.
4. **Most images are currently offline** (the Sirv account is deactivated; see
   README.md). Do not "fix" it by deleting portfolio data.
5. **`server/migrations/*.sql` run on every start**, so every statement must be
   idempotent. Changing an existing table needs a versioned migration. A new
   file must also be added to `MIGRATIONS` in `server/src/db.rs`.

## Conventions

- Do not migrate the CDN or image hosting unless that is the task.
- Do not add dependencies for something a few lines of code can do.
- Preserve existing URLs, canonical tags, SEO copy and design unless the task
  is explicitly about changing them.
- Redirects and headers for the Netlify deployment go in `netlify.toml` only.
- Secrets are never prefixed `VITE_`.
- Keep diffs small and comment only where the reason is not obvious.
