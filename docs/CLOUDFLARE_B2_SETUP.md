# Cutover: Backblaze B2, Cloudflare and the VPS

Do these in order and change the `supf.in` DNS last. Dashboard labels change
from time to time.

## 1. Media bucket (public)

1. Create a bucket with **Files in Bucket: Public**.
2. Bucket Info: `{"Cache-Control":"public, max-age=31536000, immutable"}`.
3. Lifecycle: **Keep only the last version**, or deleted files keep using space.
4. CORS, so the admin panel can upload:

```bash
b2 bucket update --cors-rules '[{
  "corsRuleName": "adminUpload",
  "allowedOrigins": ["https://supf.in"],
  "allowedOperations": ["s3_put"],
  "allowedHeaders": ["content-type", "cache-control"],
  "maxAgeSeconds": 3600
}]' <bucket-name> allPublic
```

Everything in this bucket can be read by anyone who has its URL. A PIN or an
unlisted album hides the list of URLs, not the files. Names are random.

## 2. Backup bucket (private)

Create a second bucket, **Private**, and set `B2_BACKUP_BUCKET` to it. If the
media key is limited to one bucket, give this one its own key in
`B2_BACKUP_KEY_ID` and `B2_BACKUP_APP_KEY`. Add a lifecycle rule that removes
old backups, for example after 30 days.

A backup is written a minute after start and then daily. Restore with the
server stopped: `gunzip`, check with `sqlite3 file.db "PRAGMA integrity_check"`,
then replace `/data/portfolio.db` and delete `portfolio.db-wal` and `-shm`.

## 3. `media.supf.in`

1. Open any file in the media bucket and note the host of its friendly URL,
   `fNNN.backblazeb2.com`.
2. Cloudflare DNS: `CNAME media -> fNNN.backblazeb2.com`, **Proxied**.
3. SSL/TLS mode: **Full (Strict)**.
4. Rules -> Transform Rules -> Rewrite URL, when hostname equals
   `media.supf.in`: dynamic path
   `concat("/file/<bucket-name>", http.request.uri.path)`.
   This also stops the host from serving other people's buckets.
5. Rules -> Cache Rules, for that hostname: eligible for cache.

Check that `https://media.supf.in/<a key>` loads.

## 4. Cache rule for the gallery API

Cloudflare does not cache JSON by default. To use the `s-maxage`, add a Cache
Rule for URI path equals `/api/portfolio`, eligible for cache, respecting the
origin headers. Leave every other `/api/` path uncached.

`CF_ZONE_ID` and `CF_API_TOKEN` (permission: Cache Purge) purge
`https://supf.in/api/portfolio` after changes. Filtered or paged URLs are not
purged and expire by themselves within five minutes.

## 5. VPS

Swap, so a burst cannot get processes killed (2 GB):

```bash
sudo fallocate -l 2G /swapfile && sudo chmod 600 /swapfile
sudo mkswap /swapfile && sudo swapon /swapfile
echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab
echo 'vm.swappiness=10' | sudo tee /etc/sysctl.d/99-swap.conf && sudo sysctl --system
```

In Dokploy, deploy `docker-compose.yml` and set the variables from
`.env.example`. The GHCR package is private at first: make it public, or add
registry credentials. The workflow only publishes the image; redeploy in
Dokploy (or add its webhook) to pick it up.

### Client IP addresses

Login and PIN attempts are limited per IP. Behind a proxy the server sees the
proxy, so **everyone shares one limit** and one person's wrong guesses lock out
all. Set `TRUST_CF_PROXY=true` to use `CF-Connecting-IP`, and firewall the VPS
so that ports 80 and 443 accept Cloudflare's address ranges only. Without the
firewall the header can be forged.

## 6. Google Drive

1. On your own computer run `rclone config`: create a remote named `gdrive`,
   type Google Drive, scope `drive.readonly`.
2. Copy that `rclone.conf` into the volume as `/data/rclone.conf`, owned by
   user `10001` (rclone rewrites it when the token refreshes).
3. Set `DRIVE_PUBLISH_ROOT` to the folder that holds `public/<category>/` and
   `clients/<slug>/`, then press **Sync Google Drive** in `/admin`.

Only 400px and 1600px WebP copies are stored. **Drive is not freed of
originals you still need:** "safe to delete" means the web copies exist, not
that the originals are saved anywhere else. A client's download button needs the
folder's share link in the album settings.

## 7. Switch over

1. Start the server and test it on a temporary hostname.
2. Upload or sync the photos. **The gallery is empty until you do.** The
   Cloudinary pre-wedding photos listed in `public/data/portfolio.json` are not
   imported automatically.
3. Point `supf.in` (and `www`) at the VPS, proxied.
4. Check `https://supf.in/api/health`, the gallery, a redirect such as
   `/pages/gallery.html`, and `/admin`.
5. Only then delete the Netlify site.
