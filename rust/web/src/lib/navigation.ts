import { linuxHost, macHost } from './platform';
import type { IconName } from '../components/Icon.svelte';

/** A page of the console: in the sidebar, and found by the quick switcher (Ctrl+K). */
export interface NavItem {
  path: string;
  label: string;
  icon: IconName;
  /** Other words the quick switcher finds it by. */
  keywords?: string;
}

/** The everyday pages; Help last. */
const pages: NavItem[] = [
  { path: '/', label: 'Home', icon: 'overview', keywords: 'overview status streaming now' },
  { path: '/library', label: 'Games', icon: 'library', keywords: 'library apps covers' },
  {
    path: '/workstations',
    label: 'Second desktop',
    icon: 'monitor',
    keywords: linuxHost ? 'second desktop work workstation workstations desktop independent workspace isolation access permissions mcp agent approval takeover' : 'second desktop work workstation workstations desktop background independent workspace isolation access permissions',
  },
  { path: '/devices', label: 'Devices', icon: 'devices', keywords: 'clients phones tablets tv paired' },
  { path: '/settings', label: 'Settings', icon: 'settings', keywords: 'preferences options every setting configuration' },
  { path: '/help', label: 'Help', icon: 'help', keywords: 'connect address log analysis findings support bundle problem report bug issue' },
];

export const primary = macHost ? pages.filter(({ path }) => path !== '/workstations') : pages;

/** Everything else: folded in the sidebar under Advanced. */
export const advanced: NavItem[] = [
  {
    path: '/troubleshoot',
    label: 'Troubleshoot',
    icon: 'maintenance',
    keywords: macHost ? 'Reports and backup' : linuxHost ? 'Restart, displays, crash reports and settings backup.' : 'maintenance quit displays layout virtual windows session remote desktop crash co-op',
  },
  {
    path: '/sessions',
    label: 'Sessions',
    icon: 'logs',
    keywords: 'history past streams stats device game fps bitrate loss duration ended failed',
  },
  {
    path: '/clips',
    label: 'Clips',
    icon: 'film',
    keywords: 'stream dvr instant replay save clip recording record video mp4 highlights',
  },
  { path: '/logs', label: 'Logs', icon: 'logs', keywords: 'log file' },
  { path: '/stream', label: 'Stream in the browser', icon: 'play', keywords: 'webrtc browser play' },
  { path: '/tokens', label: 'API tokens', icon: 'key', keywords: 'api token automation' },
  { path: '/webhooks', label: 'Webhooks', icon: 'link', keywords: 'webhook events automation' },
];

/** Whether the sidebar marks this item as the page shown: its path and the pages under it. */
export function isCurrent(item: NavItem, path: string): boolean {
  return item.path === '/' ? path === '/' : path === item.path || path.startsWith(`${item.path}/`);
}
