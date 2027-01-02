# Sumit Ubale Photography

Editorial photography portfolio for Sumit Ubale — wedding, pre-wedding and
candid photography in Shrigonda, Ahilyanagar and across Maharashtra.

**Live:** https://supf.in

A React 19 single-page app built with Vite 8 and prerendered to static HTML by
vite-react-ssg, with GSAP + ScrollTrigger for motion and Lenis for smooth
scrolling. A small Rust server in `server/` serves the site and its API from a VPS.

---

## Quick start

Needs Node.js (22 is known to work).

```bash
git clone <repo-url>
cd Portfolio-Sumit-Ubale
npm install
npm run dev
```

| Command | Does |
| --- | --- |
| `npm run dev` | Vite dev server |
| `npm run build` | typecheck, then prerender every route into `dist/` |
| `npm run preview` | preview the built site |
| `npm run lint` | oxlint |
| `npm run check:data` | check the gallery API shape and that no dead CDN URL remains |

---


## Server (`server/`)

```bash
npm run build              # at the repository root
cd server
cargo run --release        # http://127.0.0.1:8080
cargo test                 # needs libvips-tools
```

Settings are listed in `.env.example`. Drive sync also needs `rclone`.

| Path | Purpose |
| --- | --- |
| `GET /api/portfolio` | public albums by category; optional `category`, `cursor`, `limit` |
| `GET /api/share/:slug`, `POST …/unlock` | unlisted and PIN client galleries |
| `/api/admin/*` | albums (`PATCH` to edit), uploads, embeds, storage, Drive sync |
| `GET /api/health` | database check |

Admin sign-in is a password with an 8-hour cookie, or Cloudflare Access. Five
wrong passwords or PINs from one address in 15 minutes get `429`.

`/admin` resizes photos in the browser to 400px and 1600px WebP and uploads them
to B2; this needs Chrome, Edge or Firefox. Originals are not stored. Videos may
be up to 20 MB; longer films are added as YouTube or Vimeo links.

Redirects and security headers are in `server/src/middleware/headers.rs`.

For local development run `cargo run` in `server/` and `npm run dev`; Vite
proxies `/api`.

## Deployment

Pushes to `main` are checked by GitHub Actions and published as
`ghcr.io/abhaynix/portfolio-sumit-ubale`, run with `docker-compose.yml`. Setup,
backups and the cutover steps are in
[docs/CLOUDFLARE_B2_SETUP.md](docs/CLOUDFLARE_B2_SETUP.md).

---

## Project structure

```
src/                    React site and admin panel
public/                 Static files; data/services.json drives /service/:slug
server/                 Rust server (axum + SQLite + B2)
tests/                  Node checks
Dockerfile              Site and server in one image
docker-compose.yml      Production service
```

## Editing content

Photos and films are managed in `/admin` or synced from Google Drive. A new
category needs an album with that category and, to get a filter chip, the slug
in `src/lib/categories.ts`.

Edit `public/data/services.json` for service pages; it is read at build time.

Motion reveals go through `src/hooks/useReveal.ts`, and content stays visible
with `prefers-reduced-motion: reduce`.

## Contact form

Submissions go to [FormSubmit](https://formsubmit.co) via its AJAX endpoint.
The browser posts to it directly, so the destination address is visible in the
client source.

---

## Author

**Sumit Ubale** — Photographer, Shrigonda / Ahilyanagar, Maharashtra
[Instagram](https://www.instagram.com/sumit_ubale_photography/)

For conventions, see [CLAUDE.md](CLAUDE.md).
