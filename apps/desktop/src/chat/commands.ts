import type { ComposerReference } from '../bridge/session';
import type { Model, ServiceTier } from '../bridge/types';

export interface SlashCommand {
  name: string;
  description: string;
  acceptsArgument?: boolean;
  insertText?: string;
  reference?: ComposerReference;
}

export const builtInCommands = [
  { name: 'status', description: 'Session, context and usage limits' },
  { name: 'plan', description: 'Switch between planning and coding' },
  { name: 'goal', description: 'Work toward a longer-running goal', acceptsArgument: true },
  { name: 'model', description: 'Choose a model and reasoning effort' },
  { name: 'reasoning', description: 'Adjust how deeply Codex reasons' },
  { name: 'permissions', description: 'Choose when Codex asks for approval' },
  { name: 'new', description: 'Start a blank chat in the same local workspace' },
  { name: 'fork', description: 'Copy this chat into a new local chat' },
  { name: 'rename', description: 'Rename this chat' },
  { name: 'archive', description: 'Archive this chat' },
  { name: 'pin', description: 'Pin or unpin this chat' },
  { name: 'mcp', description: 'Open MCP status for this workspace' },
  { name: 'usage', description: 'Open usage limits and context details' },
  { name: 'feedback', description: 'Open the Codex feedback dialog' },
  { name: 'memories', description: 'Configure memories for this chat' },
  { name: 'fast', description: 'Toggle the Fast service tier when available' },
  { name: 'project', description: 'Choose a project for new chats' },
  { name: 'init', description: 'Create an AGENTS.md scaffold for this project' },
  { name: 'mention', description: 'Choose a workspace file to mention' },
  { name: 'ide-context', description: 'Share the active RAW editor selection' },
  { name: 'compact', description: 'Compact this chat context' },
  { name: 'review', description: 'Review changes or compare against a base branch', acceptsArgument: true },
] as const satisfies readonly SlashCommand[];

// A typed, unavailable desktop command must not become a message to the model.
const contextualNames = new Set<string>([
  ...builtInCommands.map((command) => command.name),
  'approve',
  'chat',
  'cloud',
  'cloud-environment',
  'local',
  'pet',
  'side',
  'worktree',
]);

export function unavailableCommand(draft: string, available: readonly SlashCommand[]) {
  const match = commandMatch(draft);
  if (!match || !contextualNames.has(match[1]) || available.some((command) => command.name === match[1])) return null;
  const argument = match[2]?.trim() ?? '';
  if (argument && !['side', 'review', 'goal'].includes(match[1])) return null;
  return { name: match[1], argument };
}

export type BuiltInCommandName = (typeof builtInCommands)[number]['name'];
export type SlashCommandHandler = (name: string, argument: string) => void | string | Promise<void | string>;

export function fastServiceTier(model: Model | undefined): ServiceTier | undefined {
  return model?.service_tiers?.find((tier) => tier.id === 'priority' || tier.name.trim().toLowerCase() === 'fast');
}

export function nonFastServiceTier(model: Model | undefined, fast: ServiceTier | undefined): string | null | undefined {
  if (!model || !fast) return undefined;
  if (model.default_service_tier !== fast.id) return null;
  return model.service_tiers?.find((tier) => tier.id !== fast.id)?.id;
}

function commandMatch(draft: string) {
  return /^\/([\w:-]+)(?:\s+([\s\S]*))?$/.exec(draft.trim());
}

export function commandInput(
  draft: string,
  available: readonly SlashCommand[] = builtInCommands,
): { name: string; argument: string } | null {
  const match = commandMatch(draft);
  const definition = match && available.find((command) => command.name === match[1]);
  if (!match || !definition) return null;
  const argument = match[2]?.trim() ?? '';
  if (argument && !definition.acceptsArgument) return null;
  return { name: definition.name, argument };
}

export function suggestions(draft: string, available: readonly SlashCommand[] = builtInCommands) {
  const match = /^\/([\w:-]*)$/.exec(draft);
  return match ? available.filter((command) => command.name.startsWith(match[1])) : [];
}
