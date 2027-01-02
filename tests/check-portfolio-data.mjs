/**
 * Checks the shape of GET /api/portfolio and that no dead CDN URL remains.
 *
 *   npm run check:data                                   # the sample response
 *   PORTFOLIO_API=https://supf.in/api/portfolio npm run check:data
 */

import assert from 'node:assert/strict'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
const url = process.env.PORTFOLIO_API

const data = url
  ? await (await fetch(url)).json()
  : JSON.parse(readFileSync(`${root}tests/fixtures/portfolio-api.json`, 'utf8'))

const { categories, images } = data.portfolio
assert.equal(categories[0]?.slug, 'all', 'the first category must be "all"')
assert.ok(data.nextCursor === null || typeof data.nextCursor === 'string', 'bad nextCursor')

for (const category of categories.slice(1)) {
  assert.ok(category.name, `category "${category.slug}" has no name`)
}

for (const [category, items] of Object.entries(images)) {
  assert.ok(categories.some(entry => entry.slug === category), `unlisted category "${category}"`)
  for (const item of items) {
    const where = `${category}/${item.id}`
    for (const field of ['id', 'title', 'src', 'alt', 'aspectRatio']) {
      assert.ok(typeof item[field] === 'string' && item[field], `${where}: missing ${field}`)
    }
    assert.ok(['image', 'video'].includes(item.type), `${where}: bad type`)
    const urls = item.embedUrl ? [item.embedUrl] : [item.thumbSrc, item.displaySrc]
    for (const value of urls) assert.match(value, /^https:\/\//, `${where}: ${value}`)
  }
}

function* files(path) {
  if (!statSync(path).isDirectory()) yield path
  else for (const name of readdirSync(path)) yield* files(`${path}/${name}`)
}

const dead = ['src', 'public', 'index.html', 'tests/fixtures']
  .flatMap(path => [...files(root + path)])
  .filter(path => readFileSync(path, 'utf8').includes('sirv.com'))
assert.deepEqual(dead, [], 'sirv.com URLs remain')
assert.ok(!JSON.stringify(data).includes('sirv.com'), 'the API returned a sirv.com URL')

console.log(`OK: ${Object.values(images).flat().length} items, no sirv.com URLs`)
