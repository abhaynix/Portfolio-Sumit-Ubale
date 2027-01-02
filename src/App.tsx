import type { RouteRecord } from 'vite-react-ssg'
import { Layout } from './Layout'

/**
 * Routes map 1:1 onto the URLs the static site served; the server 301s the
 * old `.html` paths onto these (server/src/middleware/headers.rs).
 */
export const routes: RouteRecord[] = [
  {
    path: '/',
    element: <Layout />,
    entry: 'src/Layout.tsx',
    children: [
      {
        index: true,
        lazy: () => import('./routes/Home'),
      },
      {
        path: 'gallery',
        lazy: () => import('./routes/Gallery'),
      },
      {
        path: 'albums',
        lazy: () => import('./routes/Albums'),
      },
      {
        path: 'portfolio',
        lazy: () => import('./routes/Portfolio'),
      },
      {
        path: 'service/:slug',
        lazy: () => import('./routes/Service'),
      },
      {
        path: 'wedding-photographer-shrigonda',
        lazy: () => import('./routes/WeddingPhotographerShrigonda'),
      },
      {
        path: 'pre-wedding-shoot-ahilyanagar',
        lazy: () => import('./routes/PreWeddingShootAhilyanagar'),
      },
      {
        path: 'cinematic-wedding-films-maharashtra',
        lazy: () => import('./routes/CinematicWeddingFilmsMaharashtra'),
      },
      {
        path: 'candid-photographer-maharashtra',
        lazy: () => import('./routes/CandidPhotographerMaharashtra'),
      },

      // One shell is prerendered; the server serves it for every client gallery.
      {
        path: 'share/:slug',
        lazy: () => import('./routes/ShareGallery'),
        entry: 'src/routes/ShareGallery.tsx',
        getStaticPaths: () => ['share/_'],
      },
      // Prerendered so the server has a page to answer unknown URLs with.
      {
        path: '404',
        lazy: () => import('./routes/NotFound'),
      },

      // 404 — must be the last route
      {
        path: '*',
        lazy: () => import('./routes/NotFound'),
      },
    ],
  },
  {
    // Outside the site Layout on purpose: the admin panel needs no navigation,
    // footer, smooth scrolling or gallery data, and keeping it separate means
    // it cannot regress the public routes. noindex is set in the route itself.
    path: '/admin',
    lazy: () => import('./routes/Admin'),
  },
]

export default routes