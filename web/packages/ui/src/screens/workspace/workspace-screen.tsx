import { useComposerDraft } from '../../lib/composer-draft';
// The workspace centre (spec 16 §9.1): a title bar (title, muted repo, ⋯; Previews, Share, Hand
// off, panel toggle), the tab strip (agents, their terminals, shells) and the selected tab — an
// agent's conversation with the composer or a terminal mirror (key belt, composer typing into the
// pane). An expanded preview (spec 06 B3.5) replaces the tab until it is collapsed back into the
// Previews panel. An agent opens on the workspace's agent view (conversation by
// default, or the agent's own terminal UI; lib/agent-view.ts); panes without an agent open on the
// terminal.
// `locked` (a popped-out pane window): only the bound pane's tabs, no sidebar or panel controls,
// and switching tabs stays inside the window.

import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ChevronDown, ChevronUp, ClipboardCopy, MessagesSquare, Cloud, CloudDownload, Minimize2, MonitorPlay, MoreHorizontal, OctagonX, PanelRight, Pencil, PictureInPicture2, Plus, RotateCcw, Search, Send, Server, Share2, Trash2 } from 'lucide-react';
import { groupBatches, hostKind, type InboxItem } from '@vibeke/core';
import { useApp, useHost, useHosts, useInboxItems, usePrefs } from '../../app/hooks';
import { emitUi, isMacLike, onAgentViewRequest, openCloudSheet, type AgentViewRequest } from '../../app/keyboard';
import { effectivePanel, layoutModeFor, rememberTab, selectedPane, togglePanelRoute, useWorkspaceRows } from '../../app/selection';
import { MenuButton as SidebarButton, useMediaQuery, useWide } from '../../app/shell';
import { useSurface } from '../../app/surface';
import { BatchCard } from '../../components/batch-card';
import { InteractionCard } from '../../components/interaction-card';
import { NewSheet } from '../../components/new-sheet';
import { SuggestReplies } from '../../components/suggest-replies';
import { PaneStateLine } from './pane-state-line';
import { Button, Empty, IconButton, Notice, Sheet, Spinner, TextField, cx } from '../../components/ui';
import { t } from '../../i18n';
import { agentViewFor, hasViewOverride, otherView, paneTabId, showFor, tabBody, type AgentView } from '../../lib/agent-view';
import { errorMessage } from '../../lib/answer';
import { composerShowsStop } from '../../lib/guards';
import { requestFileLine } from '../../lib/file-focus';
import { useSoftKeyboard } from '../../lib/use-soft-keyboard';
import { TAB_PANEL_ID, tabDomId } from '../../lib/tabs-nav';
import { keyLabel } from '../../lib/shortcuts';
import { noteUnsupported, supported } from '../../lib/supports';
import type { PaneRow } from '../../lib/tree';
import { runKey } from '../../lib/tree';
import { mentionablePanes } from '../../lib/mentions';
import type { WorkspaceRow } from '../../lib/workspaces';
import { navigate, type PanelKind, type WorkspaceRoute } from '../../router';
import { HandoffSheet } from '../handoff';
import { usePaneActions, type PaneActions } from '../pane/actions';
import { ActionBelt, type BeltTab } from '../pane/belt';
import { Composer } from '../pane/composer';
import { QueuedInputs } from '../../components/queued-inputs';
import { ShareSheet } from '../share';
import { BgChip } from '../../components/bg-chip';
import { Conversation } from './conversation';
import { useWorkspaceShots } from '../../app/screenshot-store';
import { showsCentreDiff } from './panel';
import { MenuButton, type MenuItem } from './menu';
import { PreviewView } from './preview-view';
import { TabStrip, workspaceTabs, type WsTab } from './tab-strip';
import { collapsePreviewRoute, livePreviewCount, panelPreviews, selectedPreview } from '../../lib/previews';
import { TerminalTab } from './terminal-tab';

const LazyCentreDiff = lazy(() => import('./panel/centre-diff'));

export function WorkspaceScreen({ route, locked = false }: { route: WorkspaceRoute; locked?: boolean }) {
  const rows = useWorkspaceRows();
  const host = useHost(route.host);
  const row = rows.find((r) => r.host === route.host && r.workspace.id === route.workspace);
  const pane = selectedPane(route, row);

  useEffect(() => {
    if (!locked && row && pane && row.panes.some((p) => p.pane.id === pane)) rememberTab(route.host, route.workspace, pane);
  }, [row?.key, pane]);

  if (!row) {
    if (!host || !host.dashboard)
      return (
        <Centre>
          <div className="flex flex-1 items-center justify-center">
            <Spinner />
          </div>
        </Centre>
      );
    return (
      <Centre title={t.workspace.notFound}>
        <Empty icon={<Server />} title={t.workspace.notFound} hint={t.workspace.notFoundHint} action={<Button onClick={() => navigate({ name: 'inbox' })}>{t.tabs.inbox}</Button>} />
      </Centre>
    );
  }
  const current = row.panes.find((p) => p.pane.id === pane);
  if (!current) {
    return (
      <Centre title={row.title} sub={row.hostName}>
        <Empty
          title={t.workspace.noPanes}
          action={
            <Button variant="primary" icon={<Plus />} onClick={() => emitUi('new-agent')}>
              {t.panes.newAgent}
            </Button>
          }
        />
      </Centre>
    );
  }
  return <Workspace route={route} row={row} current={current} locked={locked} />;
}

/** The tab the route selects (`show` = `term` / `conversation`; else the pane's default). */
export function currentTabId(current: PaneRow, show: string | null | undefined, view: AgentView = 'conversation'): string {
  return paneTabId(current.pane.id, !!current.run, show, view);
}

function Workspace({ route, row, current, locked }: { route: WorkspaceRoute; row: WorkspaceRow; current: PaneRow; locked: boolean }) {
  // Keeps the workspace's screenshots live so the panel button can show that something new arrived.
  const unreadShots = useWorkspaceShots(locked ? null : row.host, locked ? null : row.workspace.id).unread.size;
  const app = useApp();
  const prefs = usePrefs();
  const host = useHost(row.host);
  const rows = useWorkspaceRows();
  const wide = useWide();
  const narrow = !useMediaQuery('(min-width: 960px)');
  const surface = useSurface();
  const mac = isMacLike(app.platform.mac);
  const [localShow, setLocalShow] = useState<string | null>(route.show ?? null);
  const show = locked ? localShow : (route.show ?? null);
  const scope = host?.info?.scope ?? host?.record.scope ?? 'view';
  const online = host?.status === 'online';
  const full = scope === 'full' && online;
  const hostRows = useMemo(() => rows.filter((r) => r.host === row.host), [rows, row.host]);
  const limited = !!host?.info?.limit || host?.info?.kind === 'share';
  const { own: previews, all: allPreviews } = useMemo(
    () => panelPreviews(row, hostRows, host?.dashboard?.previews, limited),
    [row, hostRows, host?.dashboard?.previews, limited],
  );
  const view = agentViewFor(prefs, row.host, row.workspace.id);
  const overridden = hasViewOverride(prefs, row.host, row.workspace.id);
  const allTabs = useMemo(() => workspaceTabs(row), [row]);
  const tabs = locked ? allTabs.filter((x) => x.pane.pane.id === current.pane.id) : allTabs;
  /** The preview that fills the centre (Expand), or null. */
  const expanded = !locked && route.expanded ? selectedPreview(route, allPreviews) : null;
  const tabId = currentTabId(current, show, view);
  // An agent showing its other view (`t:`/`c:` from ?show=) is still its own tab in the strip.
  const tab: WsTab | null = allTabs.find((x) => x.id === tabId) ?? (current.run && /^[tc]:/.test(tabId) ? (allTabs.find((x) => x.id === `a:${current.pane.id}`) ?? null) : null);
  const body = tabBody(tabId, view);
  const hasAgents = locked ? !!current.run : row.panes.some((p) => p.run);
  /** Find works in the terminal and in an agent's conversation. */
  const findable = !expanded && (body === 'terminal' || (body === 'conversation' && !!current.run));
  /** What the toggle shows as on: the agent body on screen, else the workspace's view. */
  const shownView: AgentView = current.run ? body : view;
  const [findOpen, setFindOpen] = useState(false);
  const keyboard = useSoftKeyboard();
  const copyRef = useRef<(() => string) | null>(null);
  // Zen: only the screen (or conversation), full size. Never kept: another pane starts without it.
  const [zen, setZen] = useState(false);
  useEffect(() => setZen(false), [current.pane.id]);
  useEffect(() => {
    if (!zen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      const el = e.target instanceof HTMLElement ? e.target : null;
      if (el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName))) return;
      if (document.querySelector('[role="dialog"],[role="alertdialog"]')) return;
      e.preventDefault();
      setZen(false);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [zen]);
  // With "Zen in landscape" on, turning a touch device sideways enters Zen and turning it back leaves.
  useEffect(() => {
    if (!prefs.zenLandscape || typeof window === 'undefined' || !window.matchMedia) return;
    const touch = window.matchMedia('(pointer: coarse)');
    const landscape = window.matchMedia('(orientation: landscape)');
    const on = (e: MediaQueryListEvent) => {
      if (touch.matches) setZen(e.matches);
    };
    landscape.addEventListener('change', on);
    return () => landscape.removeEventListener('change', on);
  }, [prefs.zenLandscape]);
  const openFile = useMemo(
    () =>
      locked
        ? undefined
        : (path: string, line?: number) => {
            requestFileLine(path, line);
            navigate({ ...route, panel: 'files', file: path, commit: null, base: null, view: null });
          },
    [locked, route],
  );
  const [sheet, setSheet] = useState<null | 'new' | 'share' | 'handoff' | 'rename-pane' | 'close-pane' | 'rename-tab' | 'close-tab'>(null);
  const inCloud = current.pane.isolation?.level === 'cloud';
  const openCloud = () => openCloudSheet(inCloud ? 'bring_back' : 'send', current);

  /** Showing a tab ends an expanded preview (the Previews panel keeps it selected). */
  const tabRoute = useCallback((r: WorkspaceRoute): WorkspaceRoute => (r.expanded ? { ...r, expanded: false } : r), []);
  const select = useCallback(
    (x: WsTab) => {
      if (locked) return setLocalShow(null);
      navigate({ ...tabRoute(route), pane: x.pane.pane.id, show: null, view: null }, { replace: true });
    },
    [locked, route, tabRoute],
  );
  const openTerminal = () => {
    const s = showFor('terminal', view);
    if (locked) return setLocalShow(s);
    navigate({ ...tabRoute(route), pane: current.pane.id, show: s, view: null }, { replace: true });
  };

  /**
   * Switch the workspace's agent view on this device (null = back to the default) and show it:
   * the selected agent's primary tab, or the first agent's when a shell is selected.
   */
  const setView = (v: AgentView | null) => {
    app.prefs.setWorkspaceView(row.host, row.workspace.id, v);
    if (locked) return setLocalShow(null);
    const target = current.run ? current : row.panes.find((p) => p.run);
    if (target) navigate({ ...tabRoute(route), pane: target.pane.id, show: null, view: null }, { replace: true });
  };
  const viewReq = useRef<(r: AgentViewRequest) => void>(() => {});
  viewReq.current = (r) => {
    if (!hasAgents) return;
    setView(r === 'toggle' ? otherView(shownView) : r === 'default' ? null : r);
  };
  useEffect(() => onAgentViewRequest((r) => viewReq.current(r)), []);

  const panelMode = layoutModeFor(typeof window === 'undefined' ? 1440 : window.innerWidth);
  const openPanel = locked ? null : effectivePanel(route, prefs, panelMode);
  const panelOpen = !!openPanel;
  const togglePanel = (kind: PanelKind = 'changes') => {
    const next = togglePanelRoute(route, app.prefs.get(), layoutModeFor(window.innerWidth), kind);
    if (next.panelOpen !== undefined) app.prefs.patch({ panelOpen: next.panelOpen });
    navigate(next.route, { replace: true });
  };

  const repo = row.workspace.root_path.split('/').filter(Boolean).pop() ?? '';
  const multiHost = useHosts().length > 1;
  const sub = narrow ? [repo, row.hostName].filter(Boolean).join(' · ') : [repo !== row.title ? repo : null, multiHost ? row.hostName : null].filter(Boolean).join(' · ');
  const canShare = full && !!host && hostKind(host.record) === 'device' && !locked;
  const popOut = surface === 'full' ? app.platform.windows?.popOutPane : undefined;
  const conn = app.conn(row.host);

  const act = async (f: () => Promise<unknown>, method?: string) => {
    try {
      await f();
      app.haptic('success');
      void conn?.refresh().catch(() => {});
    } catch (e) {
      if (!method || !noteUnsupported(row.host, method, e)) app.toast(errorMessage(e), 'error');
    }
  };

  const hostTab = current.tab;
  const tabMenu =
    full && hostTab && supported(row.host, 'tab.rename')
      ? {
          rename: () => setSheet('rename-tab'),
          close: () => setSheet('close-tab'),
          focus: () => void act(() => conn!.request('tab.focus', { tab: hostTab.id }), 'tab.focus'),
        }
      : null;

  const newTerminal = async () => {
    if (!conn) return;
    try {
      // Like the TUI: the new terminal starts in the folder of the pane on screen, not the workspace root.
      const cwd = current.pane.cwd;
      const r = await conn.request('tab.create', { workspace: row.workspace.id, ...(cwd ? { cwd } : {}) });
      void conn.refresh().catch(() => {});
      navigate({ ...route, pane: r.root_pane.id, show: null, view: null });
    } catch (e) {
      app.toast(errorMessage(e), 'error');
    }
  };

  const wsMenu: (MenuItem | 'sep' | false)[] = [
    !locked && !limited && { label: t.agentInbox.title, icon: <MessagesSquare />, onSelect: () => togglePanel('agents') },
    { label: t.tabs2.renamePane, icon: <Pencil />, disabled: !full, onSelect: () => setSheet('rename-pane') },
    hasAgents && overridden && { label: t.tabs2.useDefaultView(t.settings.agentViews[prefs.agentView]!), icon: <RotateCcw />, onSelect: () => setView(null) },
    findable && { label: body === 'terminal' ? t.tabs2.findInTerminal : t.tabs2.findInConversation, icon: <Search />, onSelect: () => setFindOpen(true) },
    body === 'terminal' && !expanded && {
      label: t.pane.copyOutput,
      icon: <ClipboardCopy />,
      onSelect: () => {
        const text = copyRef.current?.() ?? '';
        if (!text) return app.toast(t.pane.outputEmpty, 'error');
        void app.platform.clipboard.writeText(text).then(() => app.toast(t.copied, 'ok'));
      },
    },
    !!popOut && { label: t.palette.popOut, icon: <PictureInPicture2 />, onSelect: () => popOut(row.host, current.pane.id) },
    narrow && canShare && { label: t.tabs2.share, icon: <Share2 />, onSelect: () => setSheet('share') },
    narrow && canShare && { label: t.tabs2.handoff, icon: <Send />, onSelect: () => setSheet('handoff') },
    narrow && canShare && { label: inCloud ? t.palette.cloudBringBack : t.palette.cloudSend, icon: inCloud ? <CloudDownload /> : <Cloud />, onSelect: openCloud },
    'sep',
    { label: t.tabs2.closePane, icon: <Trash2 />, tone: 'danger', disabled: !full, onSelect: () => setSheet('close-pane') },
  ];

  const titleBlock = (
    <div className={cx('flex min-w-0 pl-0.5', narrow ? 'flex-1 flex-col leading-tight' : 'items-baseline gap-2')}>
      <span className="flex min-w-0 items-center gap-1.5">
        <h1 className={cx('truncate font-semibold', narrow ? 'text-[15px]' : 'text-[14px]')}>{row.title}</h1>
        <BgChip run={current.run} />
      </span>
      {sub && <span className={cx('truncate text-muted', narrow ? 'text-xs' : 'text-[13px]')}>{sub}</span>}
    </div>
  );
  // Previews: opens / closes the panel on Previews, with the number of live previews.
  const live = livePreviewCount(previews);
  const previewButton = allPreviews.length > 0 && !locked && (
    <IconButton
      label={`${t.tabs2.previewsButton(live)} (${keyLabel(mac, 'mod+shift+b')})`}
      aria-keyshortcuts={mac ? 'Meta+Shift+B' : 'Control+Shift+B'}
      active={openPanel === 'previews' || !!expanded}
      onClick={() => togglePanel('previews')}
      className="relative"
    >
      <MonitorPlay />
      {live > 0 && (
        <span aria-hidden className="absolute -right-0.5 -top-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-add px-0.5 text-2xs font-semibold leading-none tabular-nums text-black">
          {live > 9 ? '9+' : live}
        </span>
      )}
    </IconButton>
  );

  return (
    <div className={cx('flex h-full min-h-0 flex-col bg-bg pt-safe', zen && 'fixed inset-0 z-40 px-safe pb-safe')}>
      {!zen && (
      <header className={cx('titlebar flex h-11 shrink-0 items-center gap-1 border-b border-border pl-3 pr-2', !wide && 'titlebar-inset pl-1.5', narrow && 'h-12')}>
        {!wide && !locked && <SidebarButton />}
        {titleBlock}
        <MenuButton label={t.tabs2.workspaceMenu} icon={<MoreHorizontal />} align={narrow ? 'right' : 'left'} items={wsMenu} />
        {!narrow && <span className="flex-1" />}
        {findable && (
          <IconButton label={t.pane.find} data-find aria-keyshortcuts="/" onClick={() => setFindOpen(true)} className={cx(narrow && 'hidden')}>
            <Search />
          </IconButton>
        )}
        {previewButton}
        {!locked && app.platform.tui && host?.status === 'online' && host.info?.kind === 'share' && host.info.features.includes('wasm_tui_share') && (
          <Button size="sm" variant="ghost" onClick={() => navigate({ name: 'tui', host: row.host, workspace: row.workspace.id, pane: current.pane.id })}>Open terminal</Button>
        )}
        {!narrow && canShare && (
          <>
            <Button size="sm" variant="ghost" icon={<Share2 />} onClick={() => setSheet('share')} className="text-muted hover:text-fg">
              {t.tabs2.share}
            </Button>
            <Button size="sm" variant="ghost" icon={<Send />} onClick={() => setSheet('handoff')} className="text-muted hover:text-fg">
              {t.tabs2.handoff}
            </Button>
            <Button size="sm" variant="ghost" icon={inCloud ? <CloudDownload /> : <Cloud />} onClick={openCloud} className="text-muted hover:text-fg">
              {inCloud ? t.tabs2.cloudBringBack : t.tabs2.cloudSend}
            </Button>
          </>
        )}
        {!locked && (
          <IconButton label={`${t.sidebar.togglePanel} (${keyLabel(mac, 'mod+3')})`} active={panelOpen} onClick={() => togglePanel()} className="relative">
            <PanelRight />
            {unreadShots > 0 && !panelOpen && <span aria-hidden className="absolute right-1 top-1 size-2 rounded-full bg-need" />}
          </IconButton>
        )}
      </header>
      )}
      {zen ? (
        <button
          type="button"
          onClick={() => setZen(false)}
          aria-label={t.pane.exitZen}
          className="vk-focus fixed bottom-[max(0.75rem,env(safe-area-inset-bottom))] left-[max(0.75rem,env(safe-area-inset-left))] z-50 inline-flex h-8 items-center gap-1.5 rounded-full border border-border bg-surface-2/90 px-3 text-xs text-muted opacity-70 shadow-[var(--shadow)] backdrop-blur hover:text-fg hover:opacity-100 pointer-coarse:h-11 pointer-coarse:text-sm"
        >
          <Minimize2 className="size-3.5" />
          {t.pane.exitZen}
        </button>
      ) : keyboard ? (
        // The soft keyboard leaves little room: the tabs give way, the status stays.
        <PaneStateLine row={current} label={tab?.label ?? ''} />
      ) : (
      <TabStrip
        tabs={tabs}
        current={expanded ? '' : (tab?.id ?? tabId)}
        onSelect={select}
        onNewAgent={full ? () => setSheet('new') : undefined}
        onNewTerminal={full ? () => void newTerminal() : undefined}
        tabMenu={tabMenu}
        locked={locked}
        viewToggle={hasAgents ? { value: shownView, mac, onChange: (v) => setView(v) } : null}
      />
      )}
      <div role="tabpanel" id={TAB_PANEL_ID} aria-labelledby={!expanded && tab && tabs.some((x) => x.id === tab.id) ? tabDomId(tab.id) : undefined} className="flex min-h-0 flex-1 flex-col">
        {!locked && showsCentreDiff(route) ? (
          <Suspense
            fallback={
              <div className="flex flex-1 items-center justify-center">
                <Spinner />
              </div>
            }
          >
            <LazyCentreDiff route={route} />
          </Suspense>
        ) : expanded ? (
          <PreviewView hostId={row.host} preview={expanded} expanded onExpand={() => navigate(collapsePreviewRoute(route), { replace: true })} />
        ) : (
          <PaneBody
            key={`${row.host}/${current.pane.id}`}
            hostId={row.host}
            row={current}
            mode={current.run && body === 'conversation' ? 'conversation' : 'terminal'}
            findOpen={findOpen}
            setFindOpen={setFindOpen}
            onOpenTerminal={openTerminal}
            zen={zen}
            setZen={setZen}
            openFile={openFile}
            copyRef={copyRef}
          />
        )}
      </div>

      <NewSheet open={sheet === 'new'} onClose={() => setSheet(null)} hostId={row.host} workspaceId={row.workspace.id} cwd={current.pane.cwd} />
      <ShareSheet row={current} open={sheet === 'share'} onClose={() => setSheet(null)} />
      <HandoffSheet row={current} open={sheet === 'handoff'} onClose={() => setSheet(null)} />
      <PromptSheet
        open={sheet === 'rename-pane'}
        title={t.tabs2.renamePane.replace('…', '')}
        label={t.panes.renamePrompt}
        initial={current.pane.title ?? ''}
        onClose={() => setSheet(null)}
        onSubmit={(v) => void act(() => conn!.request('pane.rename', { pane: current.pane.id, title: v || null }))}
      />
      <ConfirmSheet
        open={sheet === 'close-pane'}
        title={t.tabs2.closePane}
        body={t.tabs2.closePaneConfirm}
        confirm={t.tabs2.closePane}
        onClose={() => setSheet(null)}
        onConfirm={() => void act(() => conn!.request('pane.close', { pane: current.pane.id }))}
      />
      {hostTab && (
        <>
          <PromptSheet
            open={sheet === 'rename-tab'}
            title={t.tabs2.renameTab}
            label={t.tabs2.renamePrompt}
            initial={hostTab.title ?? ''}
            onClose={() => setSheet(null)}
            onSubmit={(v) => void act(() => conn!.request('tab.rename', { tab: hostTab.id, title: v || null }), 'tab.rename')}
          />
          <ConfirmSheet
            open={sheet === 'close-tab'}
            title={t.tabs2.closeTab}
            body={t.tabs2.closeTabConfirm}
            confirm={t.tabs2.closeTab}
            onClose={() => setSheet(null)}
            onConfirm={() => void act(() => conn!.request('tab.close', { tab: hostTab.id }), 'tab.close')}
          />
        </>
      )}
    </div>
  );
}

// ---- a pane: conversation or terminal, approvals, composer ----------------------------------

function PaneBody({
  hostId,
  row,
  mode,
  findOpen,
  setFindOpen,
  onOpenTerminal,
  zen,
  setZen,
  openFile,
  copyRef,
}: {
  hostId: string;
  row: PaneRow;
  /** `conversation` (agents only) or `terminal` (the pane's own screen, an agent's TUI too). */
  mode: AgentView;
  findOpen: boolean;
  setFindOpen(v: boolean): void;
  onOpenTerminal(): void;
  zen: boolean;
  setZen(v: boolean): void;
  openFile?: (path: string, line?: number) => void;
  copyRef: { current: (() => string) | null };
}) {
  const app = useApp();
  const host = useHost(hostId);
  const inbox = useInboxItems();
  const run = row.run;
  const dash = host?.dashboard;
  const mentionPanes = useMemo(() => (dash ? mentionablePanes(dash, row.pane.workspace) : []), [dash, row.pane.workspace]);
  const scope = host?.info?.scope ?? host?.record.scope ?? 'view';
  const online = host?.status === 'online';
  const canType = scope === 'full' && online;
  const working = run?.execution.value === 'working' || run?.execution.value === 'starting';
  const term = mode === 'terminal';
  const [refreshKey, setRefreshKey] = useState(0);
  const burstRef = useRef<(() => void) | null>(null);
  const composerRef = useRef<HTMLDivElement>(null);
  const onSent = useCallback(() => {
    burstRef.current?.();
    setRefreshKey((k) => k + 1);
  }, []);
  const dialogsRef = useRef<HTMLDivElement>(null);
  /** Point at a dialog card (a failed send because one is open, or a slash command that opened one). */
  const focusDialog = useCallback((id: string | null) => {
    // The card may arrive with the next dashboard refresh: try now and once more shortly.
    const go = () => {
      const root = dialogsRef.current ?? document;
      const el = (id ? root.querySelector<HTMLElement>(`[data-interaction="${CSS.escape(id)}"]`) : null) ?? root.querySelector<HTMLElement>('[data-kind="picker"]');
      el?.scrollIntoView?.({ block: 'nearest' });
      el?.focus({ preventScroll: true });
      return !!el;
    };
    if (!go()) setTimeout(go, 400);
  }, []);
  const paneActions = usePaneActions(hostId, row.pane.id, run, scope, onSent, focusDialog);
  // The terminal types into the pane (`pane.send_text` + Enter), even when an agent runs there:
  // the user is talking to the agent's own interface, not prompting it through the host.
  const actions = useMemo<PaneActions>(() => (term ? { ...paneActions, text: (s, o) => paneActions.text(s, { ...o, raw: true }) } : paneActions), [paneActions, term]);
  const [text, setText] = useComposerDraft(hostId, row.pane.id, !term);
  const [belt, setBelt] = useState<BeltTab | null>(null);
  const [noEcho, setNoEcho] = useState(false);
  const cards = inbox.filter((it) => it.host_id === hostId && it.interaction.pane === row.pane.id);
  // In the conversation, an open picker / unknown dialog sits above the composer (which pauses);
  // in the terminal it stays in the dock with the other cards.
  const dialogs = !term ? cards.filter((c) => c.interaction.kind === 'picker') : [];
  const otherCards = !term ? cards.filter((c) => c.interaction.kind !== 'picker') : cards;

  // Viewing a finished run marks it seen.
  useEffect(() => {
    if (run) app.prefs.markSeen(runKey(hostId, run.id), run.done_rev);
  }, [run?.id, run?.done_rev]);

  /** Typing focus: the composer's text box (clicking the screen puts the caret there). */
  const focusComposer = useCallback(() => {
    composerRef.current?.querySelector<HTMLTextAreaElement>('textarea')?.focus({ preventScroll: true });
  }, []);
  // Switching to the terminal on a pointer device: ready to type.
  useEffect(() => {
    if (!term || !canType) return;
    if (typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches) return;
    const active = document.activeElement;
    // Keep focus where the user put it (a tab being walked with the arrow keys, a field…); only
    // from nowhere or from the view toggle does typing focus move to the composer.
    if (active && active !== document.body && !active.closest('[data-view-toggle]')) return;
    focusComposer();
  }, [term, canType]);

  /** A suggested reply replaces the draft; the user edits and sends it. */
  const fillDraft = useCallback(
    (s: string) => {
      setText(s);
      setTimeout(focusComposer, 0);
    },
    [setText, focusComposer],
  );

  const beltEl = (
    <ActionBelt
      tab={term ? belt : (belt ?? 'keys')}
      setTab={setBelt}
      actions={actions}
      harness={run?.harness ?? null}
      canType={canType}
      onInsert={(s) => setText((cur) => (cur ? `${cur} ${s}` : s))}
      suggest={!term && run ? { hostId, pane: row.pane.id, run, fill: fillDraft } : undefined}
      zen={zen}
      setZen={setZen}
    />
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {mode === 'conversation' && run ? (
        <Conversation
          hostId={hostId}
          pane={row.pane.id}
          run={run}
          cwd={run.cwd ?? row.pane.cwd}
          refreshKey={refreshKey}
          onOpenTerminal={onOpenTerminal}
          findOpen={findOpen}
          setFindOpen={setFindOpen}
          openFile={openFile}
          tail={
            otherCards.length > 0 || canType ? (
              <>
                {otherCards.length > 0 && <Approvals items={otherCards} onOpenTerminal={onOpenTerminal} />}
                {canType && otherCards.length === 0 && <SuggestReplies hostId={hostId} pane={row.pane.id} run={run} onPick={fillDraft} />}
              </>
            ) : null
          }
        />
      ) : (
        <>
          <TerminalTab
            hostId={hostId}
            pane={row.pane.id}
            working={working}
            findOpen={findOpen}
            setFindOpen={setFindOpen}
            onNoEcho={setNoEcho}
            burstRef={burstRef}
            onActivate={canType && !zen ? focusComposer : undefined}
            cwd={run?.cwd ?? row.pane.cwd}
            openFile={openFile}
            copyRef={copyRef}
          />
          {cards.length > 0 && <ApprovalDock items={cards} onOpenTerminal={onOpenTerminal} />}
        </>
      )}
      <div className={cx('shrink-0', !zen && 'pb-safe')}>
        {dialogs.length > 0 && (
          <div ref={dialogsRef} className="mx-auto max-h-[55vh] w-full max-w-[780px] overflow-y-auto px-3 pb-2 sm:px-4" data-dialogs>
            <Approvals items={dialogs} onOpenTerminal={onOpenTerminal} />
          </div>
        )}
        {/* Zen keeps open pickers (the agent waits for them) and hides the rest. */}
        <div className={cx('mx-auto w-full max-w-[780px] space-y-1 px-3 empty:hidden sm:px-4', zen && 'hidden')}>
          {term && noEcho && canType && <Notice tone="warn">{t.composer.password}</Notice>}
          {!online && <Notice tone="warn">{t.composer.offline}</Notice>}
          {online && scope === 'view' && <Notice>{t.composer.readOnly}</Notice>}
          {online && scope === 'approve' && (
            <Notice
              action={
                composerShowsStop(run, host?.dashboard?.interactions, '') ? (
                  <Button size="sm" variant="outline" icon={<OctagonX />} onClick={() => void actions.interrupt()}>
                    {t.pane.interrupt}
                  </Button>
                ) : undefined
              }
            >
              {t.composer.approveOnly}
            </Notice>
          )}
        </div>
        {/* Messages the agent's harness holds until it can read them, with Send now. */}
        {!zen && run && <QueuedInputs hostId={hostId} run={run} canSend={canType} />}
        {/* Terminal: the key belt stays on screen (keys, quick replies, agent commands). */}
        {!zen && term && <div data-belt>{beltEl}</div>}
        {!zen && canType && (
          <div ref={composerRef}>
            <Composer
              hostId={hostId}
              actions={actions}
              text={text}
              setText={setText}
              isAgent={!!run && !term}
              placeholder={term && run ? t.composer2.placeholderTerm : undefined}
              sttAvailable={host?.info?.features.includes('stt') ?? false}
              run={run}
              interactions={host?.dashboard?.interactions}
              more={term ? undefined : beltEl}
              locked={dialogs.length > 0}
              paneId={row.pane.id}
              workspaceId={row.pane.workspace}
              mentionPanes={mentionPanes}
            />
          </div>
        )}
      </div>
    </div>
  );
}

/** Approvals under the terminal: a collapsible dock, so they are never lost behind the screen. */
function ApprovalDock({ items, onOpenTerminal }: { items: InboxItem[]; onOpenTerminal?(): void }) {
  const [open, setOpen] = useState(true);
  return (
    <div className="shrink-0 border-t border-border bg-bg" data-approval-dock>
      <button type="button" aria-expanded={open} className="vk-focus flex h-9 w-full items-center gap-2 px-3 text-sm font-medium" onClick={() => setOpen(!open)}>
        <span className="size-2 rounded-full bg-need-strong" />
        {t.pane.cards(items.length)}
        <span className="flex-1" />
        {open ? <ChevronDown className="size-4 text-muted" /> : <ChevronUp className="size-4 text-muted" />}
      </button>
      {open && (
        <div className="max-h-[40vh] overflow-y-auto px-3 pb-2">
          <Approvals items={items} onOpenTerminal={onOpenTerminal} />
        </div>
      )}
    </div>
  );
}

/** Open approvals of the pane: one compact card each, or a batch card for identical requests. */
function Approvals({ items, onOpenTerminal }: { items: InboxItem[]; onOpenTerminal?(): void }) {
  const batches = groupBatches(items);
  const inBatch = new Set(batches.flatMap((b) => b.items.map((i) => i.interaction.id)));
  return (
    <div className="space-y-2" data-nav-list>
      {batches.map((b) => (
        <BatchCard key={b.fingerprint} batch={b} showHost={false} variant="compact" />
      ))}
      {items
        .filter((i) => !inBatch.has(i.interaction.id))
        .map((c) => (
          <InteractionCard key={c.interaction.id} item={c} variant="compact" onOpenTerminal={onOpenTerminal} />
        ))}
    </div>
  );
}

// ---- small sheets ----------------------------------------------------------------------------

function PromptSheet({ open, title, label, initial, onClose, onSubmit }: { open: boolean; title: string; label: string; initial: string; onClose(): void; onSubmit(v: string): void }) {
  const [v, setV] = useState(initial);
  useEffect(() => {
    if (open) setV(initial);
  }, [open]);
  return (
    <Sheet open={open} onClose={onClose} title={title}>
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          onClose();
          onSubmit(v.trim());
        }}
      >
        <TextField label={label} value={v} autoFocus onChange={(e) => setV(e.target.value)} />
        <Button variant="primary" block type="submit">
          {t.save}
        </Button>
      </form>
    </Sheet>
  );
}

function ConfirmSheet({ open, title, body, confirm, onClose, onConfirm }: { open: boolean; title: string; body: string; confirm: string; onClose(): void; onConfirm(): void }) {
  return (
    <Sheet open={open} onClose={onClose} title={title} role="alertdialog">
      <p className="text-sm text-muted">{body}</p>
      <div className="mt-4 flex gap-2">
        <Button className="flex-1" variant="outline" onClick={onClose}>
          {t.cancel}
        </Button>
        <Button
          className="flex-1"
          variant="danger"
          onClick={() => {
            onClose();
            onConfirm();
          }}
        >
          {confirm}
        </Button>
      </div>
    </Sheet>
  );
}

function Centre({ title, sub, children }: { title?: string; sub?: string; children: ReactNode }) {
  const wide = useWide();
  return (
    <div className="flex h-full min-h-0 flex-col pt-safe">
      <header className={cx('titlebar flex h-11 shrink-0 items-center gap-2 border-b border-border px-3', !wide && 'titlebar-inset pl-1.5')}>
        {!wide && <SidebarButton />}
        <div className="flex min-w-0 flex-1 items-baseline gap-2">
          {title && <h1 className="truncate text-[14px] font-semibold">{title}</h1>}
          {sub && <span className="truncate text-[13px] text-muted">{sub}</span>}
        </div>
      </header>
      {children}
    </div>
  );
}

