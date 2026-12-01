import { expect, it } from 'vitest';
import { builtInCommands, commandInput, fastServiceTier, nonFastServiceTier, suggestions } from './commands';

it('recognizes implemented commands and preserves ordinary slash text', () => {
  expect(commandInput('/status')).toEqual({ name: 'status', argument: '' });
  expect(commandInput('/goal Review the project')).toEqual({ name: 'goal', argument: 'Review the project' });
  for (const input of ['/workspace/test', '/status.json', '/unknown', '/model is a path', 'Explain /status'])
    expect(commandInput(input)).toBeNull();
  expect(suggestions('/sta').map((command) => command.name)).toEqual(['status']);
  expect(suggestions('/workspace/test')).toEqual([]);
});

it('supports context-specific and catalog-provided commands without advertising unavailable actions', () => {
  const commands = [
    ...builtInCommands.filter((command) => command.name === 'status'),
    { name: 'archive', description: 'Archive this chat' },
    { name: 'prompts:review', description: 'Review changes', acceptsArgument: true },
  ];
  expect(suggestions('/a', commands).map((command) => command.name)).toEqual(['archive']);
  expect(commandInput('/archive', commands)).toEqual({ name: 'archive', argument: '' });
  expect(commandInput('/fast', commands)).toBeNull();
  expect(commandInput('/prompts:review scope=local', commands)).toEqual({
    name: 'prompts:review',
    argument: 'scope=local',
  });
});

it('uses the Fast tier ID from the active model catalog', () => {
  const model = {
    id: 'fixture',
    name: 'Fixture',
    description: '',
    efforts: [],
    default_effort: '',
    default_service_tier: 'native-fast-id',
    service_tiers: [
      { id: 'native-fast-id', name: 'Fast', description: '' },
      { id: 'standard', name: 'Standard', description: '' },
    ],
  };
  const fast = fastServiceTier(model);
  expect(fast?.id).toBe('native-fast-id');
  expect(nonFastServiceTier(model, fast)).toBe('standard');
  expect(nonFastServiceTier({ ...model, default_service_tier: 'standard' }, fast)).toBeNull();
  expect(nonFastServiceTier({ ...model, default_service_tier: null }, fast)).toBeNull();
  expect(nonFastServiceTier({ ...model, service_tiers: [model.service_tiers[0]] }, fast)).toBeUndefined();
  expect(
    fastServiceTier({ id: 'fixture', name: 'Fixture', description: '', efforts: [], default_effort: '' }),
  ).toBeUndefined();
});
