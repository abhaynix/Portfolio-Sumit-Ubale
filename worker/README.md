# supf-media-proxy

A Cloudflare Worker that serves `/thumbs/`, `/display/` and `/reels/` from a
public Backblaze B2 bucket.

## Before you switch to it

[docs/CLOUDFLARE_B2_SETUP.md](../docs/CLOUDFLARE_B2_SETUP.md) describes
`media.supf.in`: a proxied CNAME with a rewrite rule and a cache rule. If that
hostname already loads your files, keep it. It caches at the edge and does not
use Worker requests. This Worker is for the time before that hostname is ready.

## Deploy with Cloudflare Git integration

1. In `wrangler.jsonc`, set `B2_HOST` and `B2_BUCKET` to the real values. The
   host is the one in a file's friendly URL. Commit the change.
2. Cloudflare dashboard: Workers & Pages, Create, Import a repository.
3. Set **Root directory** to `worker` and **Deploy command** to
   `npx wrangler deploy`.

Do not set these two values only under **Settings -> Variables and Secrets**.
Each deploy writes the `vars` from `wrangler.jsonc` over the dashboard values.
The bucket name and host are not secrets: the bucket is public.

## Connect the site

1. Copy the URL, `https://supf-media-proxy.<your-subdomain>.workers.dev`.
2. Set `MEDIA_CDN_URL` to it in the environment of the Rust `/server`, then
   redeploy the server. No trailing path.
3. The Content-Security-Policy needs no edit. `server/src/middleware/headers.rs`
   adds the `MEDIA_CDN_URL` value to `img-src` and `media-src`. Do not add
   `https://*.workers.dev`: that would allow every Worker of every account.

To go back, set `MEDIA_CDN_URL` to its old value.

## Caching and cost

- Browsers cache each file for one year (`Cache-Control: immutable`).
- `caches.default` is documented to work on custom domains. Do not expect
  `X-Edge-Cache: HIT` on `*.workers.dev`. With a custom domain, it starts to
  work with no code change. The cache is per data center.
- Without an edge cache, each new visitor causes one Worker request and one B2
  download per file.
- The Workers Free plan has a daily request limit (100,000). A gallery page
  uses one request for each image.
- B2 to Cloudflare transfer is free through the Bandwidth Alliance. Confirm it
  in your B2 usage report after the first days.

## Commands

```bash
npm ci
npm test
npm run typecheck
npm run dev
npx wrangler deploy --dry-run
```
