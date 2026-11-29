import { common } from './common';
import { app } from './app';
import { navigation } from './navigation';
import { settings } from './settings';
import { chat } from './chat';
import { files } from './files';
import { jobs } from './jobs';
import { terminal } from './terminal';
import { transfers } from './transfers';
import { usage } from './usage';

export const catalogs = { common, app, navigation, settings, chat, files, jobs, terminal, transfers, usage };
export const zh = {
  ...common,
  ...app,
  ...navigation,
  ...settings,
  ...chat,
  ...files,
  ...jobs,
  ...terminal,
  ...transfers,
  ...usage,
};
export type Message = keyof typeof zh;
