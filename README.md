# Sumit Ubale Photography

Editorial photography portfolio for Sumit Ubale — wedding, pre-wedding and
candid photography in Shrigonda, Ahilyanagar and across Maharashtra.

**Live:** https://supf.in

A React 19 single-page app built with Vite 8 and prerendered to static HTML by
vite-react-ssg, with GSAP + ScrollTrigger for motion and Lenis for smooth
scrolling. A small Rust server in `server/` is being built to replace the
Netlify Functions.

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
| `npm run check:data` | verify filter chips and portfolio data agree |

---

## Rust server

Needs current stable Rust and a C compiler (SQLite is compiled in).

```bash
npm run build              # at the repository root
cd server
cargo run --release        # http://127.0.0.1:8080
cargo test
```

It does three things:

- `GET /api/health` returns `{"status":"ok","db":"connected"}`, or `503` if
  SQLite cannot be queried.
- Serves `dist/`. Files under `/assets/` that exist are cached as immutable and
  HTML is revalidated. Unknown routes get `404.html` with a 404 status if the
  build has one, and otherwise `index.html`.
- Manages albums and media under `/api/admin`, stored in SQLite and B2.

On startup it opens the SQLite database (WAL mode) and creates the `albums`,
`media`, `jobs` and `uploads` tables if they are missing. It runs two worker threads and shuts down cleanly on SIGINT or SIGTERM.

Settings come from the environment or a `.env` file (see `.env.example`):

| Variable | Default |
| --- | --- |
| `PORT` | `8080` |
| `HOST` | `127.0.0.1` |
| `DB_PATH` | `./data/portfolio.db` |
| `STATIC_DIR` | `../dist` |
| `RUST_LOG` | `info,tower_http=info` |
| `B2_ENDPOINT`, `B2_REGION`, `B2_BUCKET`, `B2_KEY_ID`, `B2_APP_KEY` | none; without them the routes that need B2 answer `503` |
| `B2_SOFT_LIMIT_BYTES` | `9500000000` |
| `AUTH_MODE` | none; `/api/admin` answers `503` |
| `ADMIN_PASSWORD_HASH`, `SESSION_SECRET` | none; required by `password` mode |
| `CF_ACCESS_TEAM_DOMAIN`, `CF_ACCESS_AUD` | none; required by `cloudflare_access` mode |
| `TRUST_CF_PROXY` | `false` |
| `CF_ZONE_ID`, `CF_API_TOKEN` | none; the edge cache is not purged |

### Admin sign-in

Every `/api/admin` route except login and logout needs it. A mode that is named
but incompletely configured stops the server from starting.

- `password`: `POST /api/admin/login` with JSON `{"password": "..."}` sets an
  8-hour `sup_admin` cookie. Five failures from one address in 15 minutes get
  `429` with `Retry-After`. The count is kept in memory, and behind a proxy
  without `TRUST_CF_PROXY` all clients share it.
- `cloudflare_access`: requests need a valid `Cf-Access-Jwt-Assertion` header,
  which Cloudflare adds for an application protecting `/api/admin`.

Creating or deleting an album, committing media and deleting media purge
`https://supf.in/api/portfolio` and
`https://supf.in/api/portfolio/albums/{slug}` from Cloudflare, by exact URL.

### Admin API

| Endpoint | Purpose |
| --- | --- |
| `POST /api/admin/albums` | create: `slug`, `title`, `category`, optional `visibility` (`public`, `unlisted`, `private`), `driveDownloadUrl`, `expiresAt` |
| `GET /api/admin/albums` | list |
| `DELETE /api/admin/albums/:id` | delete the album, its media and their objects |
| `POST /api/admin/media/presign` | `albumId`, `kind` (`image` or `video`), `thumbBytes`, `displayBytes`, `aspectRatio`, `alt` -> two upload URLs |
| `POST /api/admin/media/commit` | `albumId`, `thumbKey`, `displayKey` -> records the uploaded media |
| `DELETE /api/admin/media/:id` | delete both objects and the record |
| `GET /api/admin/storage` | bytes used against the soft limit and the 10 GB free tier |

Uploading takes three steps: presign, `PUT` each file to its URL with the
returned `headers`, then commit. The URLs last 10 minutes. Files default to
`.webp` (`.mp4` for a video display file); `thumbExt` and `displayExt` choose
`webp`, `avif`, `jpg`, `jpeg`, `mp4` or `webm`.

A presigned upload counts towards the soft limit until it is committed or, after
an hour, removed by a later presign. Past the limit, presign answers `507`. The
count covers only what this server recorded, not other files in the bucket.

### B2 setup for the server

The application key needs to read, write and delete files in the bucket.

- **Lifecycle rule (required):** set the bucket to *Keep only the last version*.
  A delete through the S3 API only hides a file, and hidden files still use
  storage.
- **CORS:** browser uploads need an S3 rule allowing `s3_put` from your origin
  with the `content-type` and `cache-control` headers. A bucket's rules are
  replaced as a whole, so keep the admin panel's rule (below) alongside it.

**Not ready to replace Netlify yet.** The admin panel still uses the functions,
and the server has none of the redirects or security headers in `netlify.toml`.

---

## ⚠️ Known issue: most gallery images are offline

The Sirv CDN account (`exdevx.sirv.com`) that hosts most of the portfolio is
**deactivated** — those URLs return HTTP 403 ("Account deactivated").

| Host | Status | Images |
|---|---|---|
| Cloudinary | working | 231 (Pre-Wedding) |
| Sirv | **dead** | 905 (everything else) |

So the **Pre-Wedding** category displays normally; the other categories render
a neutral "Image unavailable" placeholder. The site itself works — the images
are simply not being served.

Fixing it needs one of:

1. reactivating the Sirv account, or
2. re-uploading the originals (Cloudinary already hosts part of the library)
   and updating the `src` values in `public/data/portfolio.json`.

The original image files are not stored in this repository.

---

## Project structure

```
src/
  App.tsx               Route table (/admin sits outside the site Layout)
  Layout.tsx            Shared navigation, footer and providers
  routes/               One component per page
  components/           admin, contact, gallery, home, landing, layout, whatsapp
  hooks/                Data, lightbox, filtering and reveal hooks
  lib/                  Site constants, categories, SEO, GSAP and B2 client
  styles/               Plain CSS
public/
  data/portfolio.json   Gallery media and categories
  data/services.json    Service page content
netlify/functions/      Admin and B2 endpoints
server/                 Rust server (axum + SQLite)
tests/                  Node checks
netlify.toml            Build, redirects and headers
```

---

## Editing content

### Adding photos

Edit `public/data/portfolio.json` under `portfolio.images.<category>`:

```jsonc
{
  "id": 12,
  "title": "Wedding Session",
  "type": "image",                      // "image" or "video"
  "src": "https://res.cloudinary.com/portfolio-sumit-ubale/image/upload/v.../photo.jpg",
  "alt": "Candid wedding photograph by Sumit Ubale in Shrigonda",
  "aspectRatio": "3/4"
}
```

Then run `npm run check:data`.

**`alt` text matters** — it is real SEO copy on a photography site, so describe
the photograph and the location rather than writing "image1".

### Adding a category

These must line up, or the category renders an empty grid:

1. a key under `portfolio.images` — the key **is** the category slug,
2. an entry in `portfolio.categories` with the same `id`,
3. the slug in the chip lists and labels in `src/lib/categories.ts`.

### Services

Edit `public/data/services.json`. It is imported at build time and each service
is prerendered at `/service/<slug>`, so rebuild after changing it.

---

## How it works

- **Galleries** fetch `/data/portfolio.json` once, then filter in memory.
  `/gallery?category=<slug>` makes a view shareable.
- **Lightbox** supports keyboard navigation and touch swipe.
- **Motion** reveals go through `src/hooks/useReveal.ts`. With
  `prefers-reduced-motion: reduce`, content renders without movement.

---

## Deployment

`netlify.toml` builds with `npm run build`, publishes `dist/` and holds the
redirects and security headers. The Rust server is not deployed yet.

### Before deploying

- [ ] `npm run build` and `npm run check:data` pass
- [ ] New pages added to `public/sitemap.xml`
- [ ] Canonical + `og:url` use `https://supf.in`
- [ ] New images have meaningful `alt` text
- [ ] Checked at mobile width and with reduced motion enabled

---

## Contact form

Submissions go to [FormSubmit](https://formsubmit.co) via its AJAX endpoint.
The browser posts to it directly, so the destination address is visible in the
client source.

---

## Admin panel (Backblaze B2)

`/admin` is a single-admin panel for the images and videos in one Backblaze B2
bucket: list, preview, upload (drag & drop, multiple files, progress) and
delete. It is `noindex, nofollow` and disallowed in `robots.txt`.

### Architecture

```
React admin UI  ->  Netlify Functions  ->  Backblaze B2 API  ->  bucket
```

B2 credentials exist only inside the functions. The browser never receives the
key id, the application key, the bucket id, or an account authorization token.

| Endpoint | Purpose |
| --- | --- |
| `/.netlify/functions/admin-login` | password -> HttpOnly session cookie |
| `/.netlify/functions/admin-logout` | clears the cookie |
| `/.netlify/functions/b2-list` | files + short-lived signed preview URLs |
| `/.netlify/functions/b2-upload` | issues a one-shot B2 upload target |
| `/.netlify/functions/b2-delete` | deletes an object |

Every endpoint except `admin-login`/`admin-logout` requires a valid session and
answers `401` without one.

### Environment variables

Copy `.env.example` to `.env` for local work, and set the same keys in Netlify
under **Site configuration -> Environment variables**:

```env
B2_KEY_ID=
B2_APPLICATION_KEY=
B2_BUCKET_ID=
B2_BUCKET_NAME=
ADMIN_PASSWORD=
```

Never prefix these with `VITE_` — that would bundle them into the client. `.env`
is gitignored; do not commit credentials.

The session cookie is an expiry timestamp signed with HMAC-SHA256, keyed off
`ADMIN_PASSWORD`. Rotating the password signs everyone out, which is the point.

### Bucket setup

Keep the bucket **private**. Previews use B2 download authorizations that
expire after an hour, so nothing is publicly readable.

The browser POSTs files directly to B2 — a Netlify Function request body is
capped near 6 MB, so videos cannot be proxied through one. That requires a CORS
rule on the bucket. Via the B2 CLI:

```bash
b2 bucket update <bucket-name> allPrivate --cors-rules '[{
  "corsRuleName": "adminUpload",
  "allowedOrigins": ["https://supf.in"],
  "allowedOperations": ["b2_upload_file"],
  "allowedHeaders": ["*"],
  "exposeHeaders": ["x-bz-file-id"],
  "maxAgeSeconds": 3600
}]'
```

Add your Netlify preview/localhost origin to `allowedOrigins` while testing.
Without this rule, listing, previewing and deleting still work — only uploading
fails, with a CORS error in the console.

### Local development

```bash
netlify dev        # serves the site AND the functions with .env loaded
```

Plain `npm run dev` does not run the functions, so `/admin` will report a
network error against `/.netlify/functions/*`.

### Accepted files

`.jpg .jpeg .png .webp .gif .mp4 .webm .mov`, up to 500 MB. The server decides
the object key and content type from its own extension allowlist — the MIME
type the browser reports is ignored. Uploads land under `images/` or `videos/`
with a sanitised filename plus a short random suffix.

---

## Author

**Sumit Ubale** — Photographer, Shrigonda / Ahilyanagar, Maharashtra
[Instagram](https://www.instagram.com/sumit_ubale_photography/)

For conventions, see [CLAUDE.md](CLAUDE.md).
