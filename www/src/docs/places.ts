/** Where each guide stands, and what stays in the repository.
 *  A document that isn't named here gets a place by the rules in library.ts, and the build says so. */

export type Product = 'rubylight' | 'nightjar'

export const products: Record<Product, { name: string; index: string; home: string }> = {
  rubylight: { name: 'Rubylight', index: 'docs/README.md', home: '/docs/' },
  nightjar: { name: 'Nightjar', index: 'client/docs/index.md', home: '/docs/nightjar/' },
}

/** The sections both documentation indexes share, in their order. The ids are the indexes' own headings.
 *  `hills` picks the horizon above a section's guides (a seed whose front hill never dips below the picture). */
export const sections = [
  { id: 'get-started', title: 'Get started', hills: 29.5 },
  { id: 'everyday-use', title: 'Everyday use', hills: 22 },
  { id: 'play-anywhere', title: 'Play anywhere', hills: 25.5 },
  { id: 'play-together', title: 'Play together', hills: 37 },
  { id: 'picture-and-smoothness', title: 'Picture and smoothness', hills: 18 },
  { id: 'controllers', title: 'Controllers', hills: 33.5 },
  { id: 'troubleshooting', title: 'Troubleshooting', hills: 10.5 },
  { id: 'reference', title: 'Reference', hills: 3 },
  // From here on for people who work on or with the apps: folded in the navigation, later in the search.
  { id: 'for-developers', title: 'For developers', hills: 6.5, inner: true },
  { id: 'engineering-notes', title: 'Engineering notes', hills: 29, inner: true },
  { id: 'project', title: 'Project', hills: 33, inner: true },
] as const satisfies readonly { id: string; title: string; hills: number; inner?: boolean }[]

export type SectionId = (typeof sections)[number]['id']

/** A document, its name in the navigation, and its address when the file's own name wouldn't be clear. */
type Place = readonly [file: string, label: string, slug?: string]

export const places: Record<Product, Partial<Record<SectionId, readonly Place[]>>> = {
  rubylight: {
    'get-started': [
      ['docs/getting-started.md', 'Install and first stream'],
      ['docs/linux.md', 'Stream from Linux'],
      ['docs/linux-install.md', 'Install on Linux'],
      ['docs/macos.md', 'Stream from a Mac'],
    ],
    'everyday-use': [
      ['docs/everyday-use.md', 'Games, devices and sharing'],
      ['docs/workstation-mode.md', 'Second desktop'],
      ['docs/usb-forwarding.md', 'USB devices'],
    ],
    'play-anywhere': [
      ['docs/play-anywhere.md', 'Ways in from outside'],
      ['docs/internet-play.md', 'Play over the internet'],
    ],
    'play-together': [
      ['docs/play-together.md', 'Which way fits'],
      ['docs/multiclient.md', 'Guests from other devices'],
      ['docs/browser-guests.md', 'Guests in the browser'],
      ['docs/nucleus-coop.md', 'Co-op and background streams'],
      ['docs/webrtc.md', 'Browser and Samsung TV'],
    ],
    'picture-and-smoothness': [
      ['docs/picture-and-smoothness.md', 'Codec, HDR and displays'],
      ['docs/frame-warp.md', 'Frame Warp'],
    ],
    controllers: [
      ['docs/controllers.md', 'Controllers, keyboard, mouse'],
      ['docs/dualsense-haptics.md', 'DualSense haptics'],
      ['docs/virtual-mouse.md', 'Virtual mouse and touchpad'],
      ['docs/microphone.md', 'Microphone'],
    ],
    troubleshooting: [
      ['docs/troubleshooting.md', 'Problems and fixes'],
      ['docs/ai-troubleshooting.md', 'AI troubleshooting'],
    ],
    reference: [
      ['docs/configuration.md', 'Settings by topic'],
      ['docs/settings.md', 'All settings'],
      ['docs/features.md', 'All features'],
      ['docs/nvenc.md', 'NVIDIA encoder'],
      ['docs/quick-sync.md', 'Intel Quick Sync'],
      ['docs/performance.md', 'Measurements'],
      ['docs/privacy.md', 'Privacy'],
    ],
    'for-developers': [
      ['docs/mcp-computer-use.md', 'MCP server'],
      ['docs/linux-mcp.md', 'Linux computer use'],
      ['docs/linux-vdisplay-install.md', 'Linux display driver'],
      ['docs/linux-vdisplay.md', 'Linux virtual displays'],
      ['docs/api.md', 'HTTP API'],
      ['docs/native-api.md', 'Native API'],
      ['docs/control-messages.md', 'Control messages'],
      ['docs/hardware-metrics.md', 'Hardware metrics'],
      ['docs/network-path.md', 'Connection route'],
      ['docs/webhooks.md', 'Webhooks'],
      ['docs/architecture.md', 'How Rubylight works'],
      ['docs/beam-racing-pyrowave.md', 'Racing the beam'],
      ['docs/code-map.md', 'Code map'],
      ['docs/building.md', 'Build Rubylight'],
      ['rust/README.md', 'Developer guide', 'developer-guide'],
      ['rust/THIRD_PARTY.md', 'Third-party code', 'third-party'],
    ],
    'engineering-notes': [['docs/performance-post-800.md', 'Profiling after 8.0.0']],
    project: [
      ['docs/code-signing-policy.md', 'Code signing policy'],
      ['docs/butterpollo-cpp.md', 'The C++ fork before'],
    ],
  },
  nightjar: {
    'get-started': [
      ['client/docs/quick-start.md', 'Quick start'],
      ['client/docs/pairing.md', 'Pairing and permissions'],
      ['client/protocol/desktop/README.md', 'Windows, Mac and Linux', 'desktop'],
      ['client/docs/steam-deck.md', 'Steam Deck and handhelds'],
      ['client/docs/ios.md', 'iPhone and iPad'],
      ['client/docs/tvos.md', 'Apple TV'],
      ['client/docs/webos.md', 'LG TVs'],
    ],
    'everyday-use': [
      ['client/docs/console.md', 'Home and the session menu'],
      ['client/docs/sharing.md', 'Clipboard, files and USB'],
      ['client/plugins/README.md', 'Design your own look', 'plugins'],
      ['client/docs/FRONTENDS.md', 'Your own launcher', 'launchers'],
      ['client/docs/json-interface.md', 'JSON for other programs'],
    ],
    'play-anywhere': [
      ['client/docs/remote-setup.md', 'Play away from home'],
      ['client/docs/recovery-and-quality.md', 'Recovery and quality'],
    ],
    'picture-and-smoothness': [
      ['client/docs/video-and-latency.md', 'Video and latency'],
      ['client/docs/real-vrr.md', 'Real VRR'],
      ['client/docs/macos-metalfx.md', 'MetalFX on a Mac'],
    ],
    controllers: [
      ['client/docs/controls.md', 'Controls'],
      ['client/docs/gamepad-navigation.md', 'Menus with a controller'],
      ['client/docs/dualsense-haptics.md', 'DualSense audio and haptics'],
    ],
    troubleshooting: [
      ['client/docs/TROUBLESHOOTING.md', 'Problems and fixes'],
      ['client/docs/stream-health.md', 'Why the stream stuttered'],
      ['client/docs/faq.md', 'Short answers'],
    ],
    reference: [
      ['client/docs/settings.md', 'All settings'],
      ['client/docs/features.md', 'All features'],
      ['client/docs/PARITY-MATRIX.md', 'What each host offers', 'host-features'],
      ['client/docs/CLIENT-PARITY.md', 'Android and desktop', 'android-and-desktop'],
      ['client/docs/devices.md', 'Device results'],
      ['client/docs/decoder-flags.md', 'Decoder flags'],
      ['client/docs/PRIVACY.md', 'Privacy'],
    ],
    'for-developers': [
      ['client/docs/building.md', 'Build Nightjar'],
      ['client/docs/code-map.md', 'Code map'],
      ['client/docs/TRANSLATIONS.md', 'Translations'],
      ['client/docs/split-screen.md', 'Split screen'],
      ['client/docs/protocol/client-roaming.md', 'Protocol: roaming'],
      ['client/docs/protocol/cursor-shape.md', 'Protocol: cursor shapes'],
      ['client/docs/protocol/frame-warp.md', 'Protocol: Frame Warp'],
      ['client/docs/protocol/motion-cover.md', 'Protocol: motion cover'],
    ],
    'engineering-notes': [
      ['client/docs/measurements.md', 'Measurements'],
      ['client/docs/mouse-pace.md', 'Mouse motion and input'],
      ['client/docs/apple-display-timing.md', 'Display timing on Apple devices'],
      ['client/docs/expected-refresh-switch.md', 'Refresh rate on Android'],
      ['client/docs/expected-hdr10.md', 'HDR on Android'],
      ['client/docs/kms-gpu-hdr.md', 'HDR without a desktop (Linux)'],
    ],
  },
}

/** What search engines and previews say about a guide whose own beginning says too little there. */
export const descriptions: Readonly<Record<string, string>> = {
  'docs/beam-racing-pyrowave.md': 'How Rubylight and Nightjar show the top of a PyroWave picture while its bottom is still on the wire, and what we measured.',
  'docs/browser-guests.md': 'Up to four friends watch your game in their own browsers, and play along if you let them. They need a link, but no app, no account and no pairing.',
  'docs/code-map.md': 'What Rubylight’s source doesn’t tell by itself: where to start, which test is the narrowest, what goes together and what went wrong before.',
  'docs/features.md': 'Everything Rubylight does, by area: picture, network, displays, sound, controllers, game library, playing together and the web console.',
  'docs/linux-mcp.md': 'How to allow approved MCP computer use on an ordinary signed-in Linux desktop, what protocols it uses, and how to revoke control immediately.',
  'docs/performance-post-800.md': 'Where Rubylight and Nightjar spent time after 8.0.0, and what was changed: AV1, HDR, recording, error correction, rendering and queues.',
  'docs/quick-sync.md': 'Rubylight on a PC with Intel graphics: how to choose the GPU, which codecs Quick Sync offers, and why the first picture can take longer.',
  'docs/troubleshooting.md': 'Fixes for common problems with Rubylight: Windows warnings, pairing, a black screen, wrong colors, stutter, sound and controllers.',
  'rust/THIRD_PARTY.md': 'The code and data from other projects in Rubylight and Nightjar, with their authors and licenses.',
  'client/docs/building.md': 'How to install Nightjar’s Android builds or build the app yourself, and how its releases are signed and published.',
  'client/docs/controls.md': 'Controllers, gyro, touch, mouse, keyboard, pen and TV remotes in Nightjar, the menu during a stream, and the shortcuts.',
  'client/docs/decoder-flags.md': 'The low-latency settings Nightjar gives each Android video decoder, what was measured, and what it leaves out on purpose.',
  'client/docs/devices.md': 'How fast Android devices decode video: the results so far, and how to measure your own device with Nightjar.',
  'client/docs/faq.md': 'Short answers about Nightjar: what you need, whether it works without Rubylight, which codec to choose, and how to play away from home.',
  'client/docs/mouse-pace.md': 'How Nightjar on Windows and Linux sends mouse motion, keys and clicks right away, even while a picture waits for the screen.',
  'client/plugins/README.md': 'How to make a look for Nightjar from one small text file: copy an example, change colors, shapes and rows, and send it in on GitHub.',
  'client/docs/TROUBLESHOOTING.md': 'Fixes for common problems with Nightjar: a PC that isn’t found, pairing, picture, sound, delay, controllers and installation.',
  'client/docs/protocol/client-roaming.md': 'A protocol extension that keeps a stream going when the device’s address changes, for example when a phone leaves Wi-Fi for mobile data.',
  'client/docs/protocol/cursor-shape.md': 'A protocol extension: the PC sends the shape of its mouse pointer and the device draws it, so that the pointer moves without a round trip.',
  'client/docs/protocol/frame-warp.md': 'How Frame Warp works between the PC and the device: what the PC learns and sends, and how a camera turn shows on the device’s next refresh.',
}

/** Folders whose Markdown files are guides. Subfolders count only when they are named. */
export const folders: Record<Product, readonly string[]> = {
  rubylight: ['docs'],
  nightjar: ['client/docs', 'client/docs/protocol'],
}

/** Plans, audits, working notes and the maintainer's own instructions: they stay in the repository, and links to them
 *  lead to GitHub. */
export const kept: readonly RegExp[] = [
  /-design\.md$/,
  /-plan\.md$/,
  /-audit-\d{4}[\d-]*\.md$/,
  /^docs\/bug-hunt-/,
  /^docs\/(b2-slice-delivery|code-signing|hardware-matrix|status|timing-record)\.md$/,
  /^client\/docs\/redesign-/,
  /^client\/docs\/(RENAME|early-decode|pyrowave-decode|pyrowave-decode-stages)\.md$/,
]

/** Documents in the repository that no page of this site links to: which hardware we tested on says little about anybody
 *  else's, and reads as if the rest weren't meant. */
export const unlinked: readonly string[] = ['docs/hardware-matrix.md']

/** Release notes: split into one page per version (notes.ts). Files named like RELEASE_NOTES_OLD.md belong to them. */
export const notes: Record<Product, { folder: string; name: RegExp }> = {
  rubylight: { folder: 'rust', name: /^RELEASE_NOTES(_\w+)?\.md$/ },
  nightjar: { folder: 'client', name: /^RELEASE_NOTES(_\w+)?\.md$/ },
}

/** What the earlier first numbers stood for, in the list of all versions. Taken from the versions' own notes. A number
 *  without a line shows what its first version brought. */
export const chapters: Record<number, string> = {
  7: 'Steadier frames at high refresh rates, and a clipboard for pictures and files',
  6: 'Friends join over the internet, and frame generation with one switch',
  4: 'Frame Warp, NVIDIA graphics cards again, and playing from a browser',
  3: 'Playing together, Dolby Vision, and sound for your receiver',
  2: 'Butterpollo becomes Rubylight, with its own virtual display',
}
