/** Addresses outside this site, in one place. */

// these two also by themselves: data/releases.ts runs in the browser too, which has no use for the others
export const host = 'https://github.com/RamazanKara/Rubylight'
export const client = 'https://github.com/RamazanKara/nightjar'

export const links = {
  host,
  client,
  hostReleases: `${host}/releases`,
  clientReleases: `${client}/releases`,
  hostIssues: `${host}/issues`,
  clientIssues: `${client}/issues`,
  ideas: `${host}/discussions/categories/ideas`,
  security: `${host}/security/advisories/new`,
  contributors: `${host}/blob/main/CONTRIBUTORS.md`,
  clientContributors: `${client}/blob/main/CONTRIBUTORS.md`,
  licence: `${host}/blob/main/LICENSE`,
  play: 'https://play.google.com/store/apps/details?id=com.butterpollo.client',
  sponsors: 'https://github.com/sponsors/RamazanKara',
  moonlight: 'https://moonlight-stream.org/',
} as const
