import { createTestServer } from './test-server.mjs';

export const server = await createTestServer({ configFile: false });
export const { schema } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
export const types = await server.ssrLoadModule('/src/lib/settings-types.ts');
export const values = await server.ssrLoadModule('/src/components/settings/values.ts');
export const { computeChanges, describeDefault, differsFromDefault, effective, numberError, toServerCommands } = values;
export const { matchesSetting, searchWords } = await server.ssrLoadModule('/src/components/settings/search.ts');
export const { settings: pending } = await server.ssrLoadModule('/src/lib/schema/extensions.ts');
export const { ALWAYS_ON } = await server.ssrLoadModule('/src/lib/schema/main.ts');
export const shipped = new Map(schema.settings.map(setting => [setting.key, setting]));
// An always-on setting ships in Debug switches with a troubleshooting description; these tests are
// about each setting's own definition, so they read it from its part file (the Debug switch itself
// is checked in SettingsHome.test.mjs).
export const parts = (await Promise.all(['basics', 'video', 'display', 'library', 'extensions']
  .map(name => server.ssrLoadModule(`/src/lib/schema/${name}.ts`)))).flatMap(part => part.settings);
export const own = new Map(parts.map(setting => [setting.key, setting]));
export const settings = new Map(schema.settings.map(setting => [
  setting.key,
  ALWAYS_ON.includes(setting.key) ? { ...own.get(setting.key), advanced: setting.advanced } : setting,
]));
export const categoryOf = setting => schema.categories.find(category => category.id === setting.category);
