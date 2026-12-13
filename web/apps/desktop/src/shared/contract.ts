// The IPC contract between the renderer (preload bridge) and the main process (spec 16 §16.1).
// Kept small and explicit: every channel here has a validator in main/validate.ts.

import type { UpdateState } from '@vibeke/ui';
import type { AnnotationPick, AppMethod, HostRecord, HostState } from '@vibeke/core';

/** Renderer → main (ipcRenderer.invoke / ipcMain.handle). */
export const INVOKE = {
  boot: 'vk:boot',
  draftGet: 'vk:draft.get',
  draftSet: 'vk:draft.set',
  /** Offline copies (`kind`: dashboard | mirror, `host`, `pane` for a mirror): JSON text or null. */
  cacheGet: 'vk:cache.get',
  cacheSet: 'vk:cache.set',
  updatesGet: 'vk:updates.get',
  updatesCheck: 'vk:updates.check',
  updatesDownload: 'vk:updates.download',
  updatesInstall: 'vk:updates.install',
  engineStart: 'vk:engine.start',
  request: 'vk:host.request',
  refresh: 'vk:host.refresh',
  reconnect: 'vk:host.reconnect',
  remove: 'vk:host.remove',
  pair: 'vk:pair',
  localConnect: 'vk:local.connect',
  localStartGateway: 'vk:local.start-gateway',
  openExternal: 'vk:shell.open-external',
  clipboardWrite: 'vk:clipboard.write',
  clipboardRead: 'vk:clipboard.read',
  settingsGet: 'vk:settings.get',
  settingsSet: 'vk:settings.set',
  window: 'vk:window',
  theme: 'vk:theme',
  /** Native file picker in main; the renderer never supplies a path. */
  chooseVibeke: 'vk:local.choose-binary',
  /** Forget the chosen executable (back to automatic discovery). */
  resetVibeke: 'vk:local.reset-binary',
  /** Native folder picker (`defaultPath?`: absolute); resolves to the chosen folder or null. */
  pickDirectory: 'vk:dialog.pick-directory',
  /** The renderer's listeners are registered: main may now send it navigation. */
  ready: 'vk:ready',
  /** Start / stop receiving `EVENT.hostEvent` for one host (`hostId`, `on: boolean`). */
  hostEvents: 'vk:host.events',
  /** Embedded preview views (spec 06 B3.5); see `PreviewOpen` and friends below. */
  previewOpen: 'vk:preview.view.open',
  previewBounds: 'vk:preview.view.bounds',
  previewGo: 'vk:preview.view.go',
  previewDevtools: 'vk:preview.view.devtools',
  previewSnapshot: 'vk:preview.view.snapshot',
  previewClose: 'vk:preview.view.close',
  /** Turn element picking on a preview view on or off (`PreviewAnnotate`). */
  previewAnnotate: 'vk:preview.view.annotate',
} as const;

/** Main → renderer (webContents.send). */
export const EVENT = {
  updates: 'vk:updates',
  hosts: 'vk:hosts',
  pairPending: 'vk:pair.pending',
  nav: 'vk:nav',
  command: 'vk:command',
  settings: 'vk:settings',
  visibility: 'vk:visibility',
  /** A host's live event (`HostEventPayload`, see host-events.ts), to windows that subscribed. */
  hostEvent: 'vk:host-event',
  /** An embedded preview view's navigation state (`PreviewViewState`), to the window that owns it. */
  previewState: 'vk:preview.view.state',
  /** An element the user picked in an annotating preview view (`PreviewPick`). */
  previewPick: 'vk:preview.view.pick',
} as const;

/**
 * App API methods the renderer may call through the main process's connections. Connection
 * management (`hello`, `client.visibility`, `events.subscribe`) and Web Push registration stay with
 * the engine.
 */
export const RENDERER_METHODS = [
  'dashboard.get',
  'browser.annotations_release',
  'browser.annotations_discard',
  'handoff.link.redeem',
  'handoff.link.status',
  'pane.read',
  'pane.send_text',
  'pane.send_keys',
  'pane.rename',
  'pane.close',
  'pane.focus',
  'agent.prompt',
  'agent.queued',
  'agent.send_now',
  'agent.commands',
  'agent.models',
  'inbox.peek',
  'inbox.publish',
  'mention.list',
  'mention.suggest',
  'mention.set',
  'agent.set_model',
  'agent.interrupt',
  'agent.transcript',
  'agent.start',
  'agent.harnesses',
  'tab.create',
  'tab.rename',
  'tab.close',
  'tab.focus',
  'preview.open',
  'preview.promote',
  'preview.forget',
  'screenshot.list',
  'screenshot.get',
  'interaction.list',
  'interaction.get',
  'interaction.answer',
  'interaction.answer_batch',
  'interaction.cancel',
  'git.status',
  'git.diff',
  'git.log',
  'fs.list',
  'fs.read',
  'worktree.list',
  'fs.browse',
  'repo.candidates',
  'attachment.put',
  'notification.list',
  'notification.read',
  'prefs.get',
  'prefs.set',
  'push.unsubscribe',
  'stt.transcribe',
  'devices.list',
  'devices.revoke',
  'ping',
  'share.create',
  'peer.invite',
  'peer.redeem',
  'peer.list',
  'peer.remove',
  'share.list',
  'share.revoke',
  'handoff.incoming.list',
  'handoff.incoming.get',
  'handoff.accept',
  'handoff.decline',
  'handoff.resume',
  'handoff.prefs',
  'handoff.send',
  'handoff.jobs',
  'handoff.cancel',
  'handoff.peers',
  'cloud.providers',
  'cloud.auth.set',
  'cloud.auth.import',
  'cloud.auth.clear',
  'cloud.box.list',
  'cloud.box.suspend',
  'cloud.box.resume',
  'cloud.box.checkpoint',
  'cloud.box.destroy',
  'cloud.box.adopt',
  'cloud.box.forget',
  'cloud.prune',
  'cloud.move',
  'cloud.jobs',
  'cloud.cancel',
  'auth.list',
  'auth.approve.decide',
  'assistant.status',
  'assistant.generate',
  'assistant.confirm',
  'assistant.get',
  'assistant.cancel',
  'search.query',
  'desk.search',
  'browser.list',
  'browser.attach_screencast',
  'browser.screencast_frame',
  'browser.detach_screencast',
  'browser.take_over',
  'browser.release',
  'browser.click',
  'browser.type',
  'browser.press',
  'browser.navigate',
  'browser.annotation_pick',
  'browser.annotation_add',
  'browser.annotation_update',
  'browser.annotation_remove',
  'browser.annotations_clear',
  'browser.annotations',
  'browser.annotations_send',
] as const satisfies readonly AppMethod[];

export type RendererMethod = (typeof RENDERER_METHODS)[number];

/** A host-state update: the order of all hosts plus the states that changed. */
export interface HostsPatch {
  /** Monotonic per app run; a renderer drops patches not newer than its snapshot. */
  version: number;
  order: string[];
  changed: HostState[];
}

/** Errors cross IPC as data so the renderer can rebuild the classes `classifyError` expects. */
export type WireError =
  | { type: 'rpc'; method: string; code: number; message: string; data?: Record<string, unknown> }
  | { type: 'unknown'; method: string; mutating: boolean; opId?: string; reason: 'timeout' | 'closed' }
  | { type: 'not_connected'; hostId: string }
  | { type: 'pairing'; code: string; message: string; channelCode?: string; closeCode?: number; refusal?: string }
  | { type: 'error'; message: string; code?: string };

export type WireResult<T> = { ok: true; value: T } | { ok: false; error: WireError };

/** Static facts the renderer needs before it renders (one fast round trip). */
export interface BootInfo {
  updates?: UpdateState;
  platform: string;
  platformName: string;
  deviceName: string;
  version: string;
  /** System accent colour `#rrggbb`, when the OS has one. */
  accent: string | null;
  settings: DesktopSettings;
  /** A local gateway socket exists (offer "Connect to this Mac" prominently). */
  localGateway: boolean;
}

export interface EngineHello {
  fingerprint: string;
  hosts: HostState[];
  /** Patch version this snapshot reflects. */
  version: number;
}

/** Desktop-only settings, persisted by main (not secret). */
export interface DesktopSettings {
  /** Electron accelerator for the quick-approvals popover; '' disables it. */
  shortcut: string;
  openAtLogin: boolean;
  /** macOS: show the Dock icon (off = menu bar only). */
  showDock: boolean;
  /**
   * The `vibeke` CLI chosen in the native picker and validated by main ('' = automatic discovery).
   * Read-only for renderers: only `chooseVibeke` / `resetVibeke` change it. (The update feed is not
   * a setting at all: it comes from the packaged app-update.yml.)
   */
  vibekePath: string;
  notifications: boolean;
  automaticUpdates: boolean;
}

/** The settings a renderer may change through `settingsSet`. */
export type RendererSettingsPatch = Partial<Pick<DesktopSettings, 'shortcut' | 'openAtLogin' | 'showDock' | 'notifications' | 'automaticUpdates'>>;

export const DEFAULT_SETTINGS: DesktopSettings = {
  shortcut: 'Alt+CommandOrControl+V',
  openAtLogin: false,
  showDock: true,
  vibekePath: '',
  notifications: true,
  automaticUpdates: true,
};

export type LocalConnectResult =
  | { ok: true; record: HostRecord }
  | {
      ok: false;
      /**
       * `cli_untrusted`: found only outside the usual install locations (confirm it in the picker);
       * `cli_invalid`: the chosen/configured executable no longer passes the checks.
       */
      code: 'cli_not_found' | 'cli_untrusted' | 'cli_invalid' | 'cli_failed' | 'gateway_not_running' | 'pair_failed' | 'bad_output';
      message: string;
      detail?: string;
    };

/** Result of the native "choose vibeke" picker. */
export type ChooseVibekeResult = { ok: true; path: string } | { ok: false; canceled: true } | { ok: false; canceled: false; message: string };

export type WindowOp =
  | { op: 'pop-out'; host: string; pane: string }
  | { op: 'open-main'; hash: string }
  | { op: 'close' }
  | { op: 'quick' };

export type Theme = 'system' | 'light' | 'dark';

/** `vk:preview.view.open`: the preview to show (`machine` '' = the host's own machine). */
export interface PreviewOpen {
  hostId: string;
  machine: string;
  url: string;
}

/** `vk:preview.view.bounds`: the placeholder's rectangle in CSS pixels of the owning window. */
export interface PreviewBounds {
  view: string;
  x: number;
  y: number;
  width: number;
  height: number;
  visible: boolean;
}

export type PreviewAction = 'back' | 'forward' | 'reload' | 'stop';

/** `vk:preview.view.go`: either a new URL or a history/loading action. */
export type PreviewGo = { view: string; url: string } | { view: string; action: PreviewAction };

/** `vk:preview.view.annotate`: pick mode for one view. */
export interface PreviewAnnotate {
  view: string;
  on: boolean;
}

/**
 * `vk:preview.view.pick` (main → renderer): the element the user clicked while annotating. The
 * screenshot is a PNG clip of the element; it is absent when the capture failed. Desktop views
 * pick elements only (no region drag).
 */
export interface PreviewPick {
  view: string;
  pick: AnnotationPick;
  image_b64?: string;
  viewport?: { w: number; h: number; dpr?: number };
}

/** `vk:preview.view.state` (main → renderer). */
export interface PreviewState {
  view: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  /** `host_offline` while the host connection is down; other values are load errors. */
  error?: string;
}

/** What the preload exposes as `window.vibeke` (see preload/index.ts). */
export interface Bridge {
  invoke(channel: (typeof INVOKE)[keyof typeof INVOKE], ...args: unknown[]): Promise<unknown>;
  on(channel: (typeof EVENT)[keyof typeof EVENT], cb: (payload: unknown) => void): () => void;
}
