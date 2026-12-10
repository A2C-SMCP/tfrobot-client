import { ChatUiCopyProvider } from '@turingfocus/chat-ui-antd';
import { usePageActive } from '@/components/Navigation/pageActivityState';
import { PageModal as Modal } from '@/components/Navigation/PageOverlays';
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ApartmentOutlined,
  LoginOutlined,
  MessageOutlined,
  ReloadOutlined,
  RobotOutlined,
} from '@ant-design/icons';
import {
  Alert,
  App as AntApp,
  Button,
  Card,
  ConfigProvider,
  Empty,
  Input,
  Select,
  Space,
  Spin,
  Tag,
  Tooltip,
  Typography,
  theme,
} from 'antd';
import {
  createTFRobotPlatformClient,
  type TFRobotConversationPlatform,
  ChatConversationView,
  ChatResourceProvider,
  ChatUiShell,
  OwnedChatProvider,
  useChatSelector,
  useConversationWorkspace,
  type ChatContentState,
  type ChatError,
  type ChatUiLabelOverrides,
  type ConversationWorkspaceBinding,
} from '@turingfocus/chat-kit';
import { useTranslation } from 'react-i18next';
import dayjs from 'dayjs';

import {
  currentEmployeeResource,
  managerContextScope,
  useManagerStore,
  type DigitalEmployeeBrief,
  type ManagerError,
} from '@/stores/managerStore';
import { info, warn } from '@/utils/logger';
import {
  chatUiLabels,
  createClientChatFactory,
  createChatSessionProvider,
  createTauriChatFetch,
  getChatDeadlineAt,
  type ChatSessionDescriptor,
} from './chatBridge';
import {
  chatRobotDisabledReason,
  orderChatRobots,
  preferredChatRobotId,
} from './availability';
import styles from './Chat.module.css';
import { useChatRestoration } from './useChatRestoration';
import { chatWorkspaceTheme } from '@/styles/theme';
import { useThemeStore } from '@/stores/themeStore';
import { createChatResourcePort } from './chatResources';

const { Text, Title } = Typography;
const EMPTY_EMPLOYEES: DigitalEmployeeBrief[] = [];
let lastSelectionRevision = 0;

// Use the device timezone; retain its offset in event tooltips and details.
function formatLocalChatTimestamp(timestamp: number): string {
  const date = dayjs(timestamp);
  return date.isValid() ? date.format('YYYY-MM-DD HH:mm:ss Z') : '—';
}

type Translator = (key: string, options?: Record<string, unknown>) => string;
type ChatThemeStyle = CSSProperties & Record<`--chat-${string}`, string>;
type ChatSelection = { scope: string; employeeId: number };

function nextSelectionRevision(): number {
  lastSelectionRevision = Math.max(lastSelectionRevision + 1, Date.now() * 1_000);
  return lastSelectionRevision;
}

function managerErrorText(t: Translator, error: ManagerError | null): string | null {
  return error === null ? null : t(`manager.errors.${error.kind}`);
}

/**
 * Attachment failures the user can recover from by retrying the attachment itself. Terminal codes
 * (missing, too large, unsupported) already explain themselves and must not advertise a retry.
 */
const RETRYABLE_ATTACHMENT_ERRORS = new Set(['network', 'timeout', 'busy']);

interface ActiveChatProps {
  descriptor: ChatSessionDescriptor;
  creator: { uid: string; name: string };
  platformId: number;
  platformContainer?: HTMLElement | null;
}

type WorkspaceSnapshot = ConversationWorkspaceBinding['snapshot'];

function contentStateFor(
  ready: boolean,
  snapshot: WorkspaceSnapshot,
  refresh: () => void,
  retrySelection: (() => void) | undefined,
  conversationLoadFailed: string,
  conversationListLoadFailed: string,
): ChatContentState {
  if (!ready) return { kind: 'loading' };
  if (snapshot.selectionStatus === 'ready') return { kind: 'ready' };
  if (snapshot.selectionStatus === 'loading') return { kind: 'loading' };
  if (snapshot.selectionStatus === 'error') {
    const error = snapshot.selectionError;
    return {
      kind: error?.code === 'network' ? 'disconnected' : 'error',
      description: conversationLoadFailed,
      ...(retrySelection === undefined ? {} : { onRetry: retrySelection }),
    };
  }
  if (snapshot.listStatus === 'error' && snapshot.selectedConversationId === undefined) {
    return {
      kind: snapshot.listError?.code === 'network' ? 'disconnected' : 'error',
      description: conversationListLoadFailed,
      onRetry: refresh,
    };
  }
  if (snapshot.listStatus === 'loading' || snapshot.listStatus === 'idle') {
    return { kind: 'loading' };
  }
  return { kind: 'empty' };
}

function ActiveChat({ descriptor, creator, platformId }: ActiveChatProps) {
  const { t, i18n } = useTranslation();
  const language = i18n.resolvedLanguage ?? i18n.language;
  const labels = useMemo(() => chatUiLabels((key, options) => t(key, options), language), [t, language]);
  const factory = useMemo(() => createClientChatFactory({
    descriptor,
    messageCreator: creator,
    platformId,
    onDiagnostic: (error: ChatError) => {
      // Only select Chat Kit's sanitized error fields; never log raw exceptions or sessions.
      void warn(`chat: diagnostic ${JSON.stringify({
        leaseId: descriptor.leaseId,
        employeeId: descriptor.employeeId,
        conversationId: error.conversationId,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
      })}`).catch(() => undefined);
    },
    onUnhandledError: () => {
      warn('chat: unhandled client callback error');
    },
  }), [creator, descriptor, platformId]);

  useEffect(() => {
    const context = { leaseId: descriptor.leaseId, employeeId: descriptor.employeeId };
    void info(`chat: host-mounted ${JSON.stringify(context)}`).catch(() => undefined);
    return () => {
      void info(`chat: host-unmounted ${JSON.stringify(context)}`).catch(() => undefined);
    };
  }, [descriptor]);

  const [resourceError, setResourceError] = useState<string>();
  const resources = useMemo(() => createChatResourcePort(descriptor.leaseId, setResourceError), [descriptor.leaseId]);
  useEffect(() => {
    let disposed = false;
    const listener = listen<{ leaseId: string; error: { code: string } }>('chat-resource-error', ({ payload }) => {
      if (!disposed && payload.leaseId === descriptor.leaseId) setResourceError(payload.error.code);
    });
    return () => { disposed = true; void listener.then((unlisten) => unlisten()).catch(() => undefined); };
  }, [descriptor.leaseId]);

  return (
    <OwnedChatProvider
      factory={factory}
      fallback={<div className={styles.centered}><Spin /></div>}
      onDisposeError={() => warn('chat: failed to dispose ChatClient cleanly')}
    >
      {resourceError && <Alert type="error" showIcon closable
        message={t(`chat.resourceErrors.${resourceError}`, { defaultValue: t('chat.resourceErrors.network') })}
        description={RETRYABLE_ATTACHMENT_ERRORS.has(resourceError)
          ? t('chat.attachmentRetryHint')
          : undefined}
        onClose={() => setResourceError(undefined)} />}
      <ChatResourceProvider port={resources} scope={descriptor.leaseId}>
        <CompactChatWorkspace labels={labels} leaseId={descriptor.leaseId} platformId={platformId} />
      </ChatResourceProvider>
    </OwnedChatProvider>
  );
}

interface CompactChatWorkspaceProps {
  leaseId?: string;
  platformId?: number;
  labels: ChatUiLabelOverrides;
}

/**
 * Renders the chat workspace with chat-kit's compact navigation: an inline
 * conversation title plus new/history entries in the header. Conversation
 * listing, creation, paging, selection and async races stay owned by the
 * workspace controller — only the navigation chrome is host-rendered.
 */
export function CompactChatWorkspace({ labels, leaseId, platformId }: CompactChatWorkspaceProps) {
  const { t } = useTranslation();
  const dark = useThemeStore((state) => state.resolved === 'dark');
  const active = usePageActive();
  const [detailMode, setDetailMode] = useState<'auto' | 'split' | 'modal'>('modal');
  const workspace = useConversationWorkspace({
    getDeadlineAt: getChatDeadlineAt,
    initialSelection: leaseId ? 'none' : 'first',
    onUnhandledError: () => warn('chat: unhandled workspace error'),
    pageSize: 50,
  });
  const restoration = useChatRestoration(workspace, leaseId, platformId);
  const [createOpen, setCreateOpen] = useState(false);
  const [title, setTitle] = useState('');
  const [historyOpen, setHistoryOpen] = useState(false);

  useEffect(() => {
    setCreateOpen(false);
    setTitle('');
  }, [workspace.controller]);

  const snapshot = workspace.snapshot;
  const visibleConversationId = useChatSelector((chat) => chat?.conversation.id);
  const refresh = useCallback(() => {
    void workspace.refresh();
  }, [workspace]);
  const retryConversationId = snapshot.selectionError?.conversationId ?? snapshot.pendingConversationId;
  const retrySelection = useMemo(
    () => (retryConversationId === undefined
      ? undefined
      : () => {
        void workspace.selectConversation(retryConversationId);
      }),
    [retryConversationId, workspace],
  );
  const conversationLoadFailed = t('chat.conversationLoadFailed');
  const conversationListLoadFailed = t('chat.conversationListLoadFailed');
  const selectionError = snapshot.selectionError;
  const retainedHistoryLoadFailed = restoration.phase === 'idle'
    && selectionError !== undefined && selectionError.code !== 'authentication'
    && retryConversationId !== undefined
    && visibleConversationId !== undefined && visibleConversationId === snapshot.selectedConversationId
    && (retryConversationId !== visibleConversationId || (
      snapshot.selectionStatus === 'ready' && selectionError.code !== 'authorization' && selectionError.code !== 'not-found'
    ));
  const historyListFailed = snapshot.listError !== undefined
    && restoration.phase !== 'list-error'
    && (snapshot.selectedConversationId !== undefined || snapshot.selectionStatus === 'error');
  const contentState: ChatContentState = restoration.phase === 'restoring' ? { kind: 'loading' }
    : restoration.phase === 'empty' ? { kind: 'empty' }
    : restoration.phase === 'load-error' ? {
      kind: snapshot.selectionError?.code === 'network' ? 'disconnected' : 'error',
      description: conversationLoadFailed,
      onRetry: restoration.retryRestore,
    }
    : restoration.phase === 'list-error' ? {
      kind: snapshot.listError?.code === 'network' ? 'disconnected' : 'error',
      description: conversationListLoadFailed,
      onRetry: restoration.retryRestore,
    }
    : retainedHistoryLoadFailed ? { kind: 'ready' }
    : contentStateFor(workspace.ready, snapshot, refresh, retrySelection, conversationLoadFailed, conversationListLoadFailed);

  const create = useCallback(async () => {
    const normalizedTitle = title.trim();
    if (normalizedTitle.length === 0 || snapshot.creating) return;
    restoration.manualSelection();
    const result = await workspace.createConversation({ title: normalizedTitle });
    if (result?.ok === true) {
      setCreateOpen(false);
      setTitle('');
    }
  }, [title, workspace, snapshot.creating, restoration]);

  const selectedConversation = snapshot.selectedConversationId === undefined
    ? undefined
    : snapshot.conversations.find((item) => item.id === snapshot.selectedConversationId);
  const compactNavigation = {
    conversationTitle: selectedConversation?.title ?? labels.conversationListLabel ?? 'Conversations',
    conversationHistoryOpen: active && historyOpen,
    conversationHistoryItems: snapshot.conversations,
    conversationHistoryLoading: snapshot.listStatus === 'loading' && snapshot.conversations.length === 0,
    conversationHistoryError: snapshot.listError && snapshot.conversations.length === 0 ? conversationListLoadFailed : undefined,
    onConversationHistoryOpenChange: setHistoryOpen,
    onNewConversation: () => setCreateOpen(true),
  };

  return (
    <ConfigProvider theme={chatWorkspaceTheme(dark)} button={{ autoInsertSpace: false }}>
      <AntApp style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      {restoration.phase === 'read-error' && <Alert type="warning" showIcon message={t('chat.readConversationPositionFailed')}
        action={<Button onClick={restoration.retryRestore}>{t('common.retry')}</Button>} />}
      {restoration.saveFailed && <Alert type="warning" showIcon message={t('chat.saveConversationPositionFailed')}
        action={<Button onClick={restoration.retrySavePosition}>{t('common.retry')}</Button>} />}
      {retainedHistoryLoadFailed && <Alert type="warning" showIcon message={conversationLoadFailed}
        action={retrySelection && <Button onClick={retrySelection}>{t('common.retry')}</Button>} />}
      {historyListFailed && <Alert type="warning" showIcon message={conversationListLoadFailed}
        action={<Button onClick={refresh}>{t('common.retry')}</Button>} />}
      <ChatUiShell
        styles={{ root: { border: 0, borderRadius: 0, flex: '1 1 0', height: 'auto', minHeight: 0 } }}
        compactNavigation={compactNavigation}
        contentState={contentState}
        conversationListLoading={!workspace.ready || snapshot.listStatus === 'loading'}
        conversations={snapshot.conversations}
        labels={labels}
        navigationMode="compact"
        onConversationSelect={(conversationId) => {
          restoration.manualSelection();
          void workspace.selectConversation(conversationId);
        }}
        pendingConversationId={snapshot.pendingConversationId}
        selectedConversationId={snapshot.selectedConversationId}
      >
        <ChatUiCopyProvider value={(key, fallback, values) =>
          t(`chat.embeddedControls.${key}`, { ...values, defaultValue: fallback })}>
          <ChatConversationView sendShortcut="enter" getDeadlineAt={getChatDeadlineAt} labels={labels}
            formatTimestamp={formatLocalChatTimestamp}
            eventDetailMode={active ? detailMode : 'split'} onEventDetailModeChange={setDetailMode} />
        </ChatUiCopyProvider>
      </ChatUiShell>
      <Modal
        cancelButtonProps={{ disabled: snapshot.creating }}
        closable={!snapshot.creating}
        confirmLoading={snapshot.creating}
        keyboard={!snapshot.creating}
        maskClosable={!snapshot.creating}
        okButtonProps={{ disabled: title.trim().length === 0 }}
        okText={labels.createConversationConfirm ?? 'Create'}
        onCancel={() => setCreateOpen(false)}
        onOk={() => { void create(); }}
        open={createOpen}
        title={labels.createConversation ?? 'New conversation'}
      >
        <Space direction="vertical" style={{ width: '100%' }}>
          {snapshot.creationError === undefined ? null : (
            <Alert message={snapshot.creationError.message} role="alert" showIcon type="error" />
          )}
          <label>
            <Typography.Text>
              {labels.createConversationTitleLabel ?? 'Conversation title'}
            </Typography.Text>
            <Input
              aria-label={labels.createConversationTitleLabel ?? 'Conversation title'}
              autoFocus
              disabled={snapshot.creating}
              onChange={(event) => setTitle(event.target.value)}
              onPressEnter={() => { void create(); }}
              placeholder={labels.createConversationTitlePlaceholder ?? 'Enter a conversation title'}
              value={title}
            />
          </label>
        </Space>
      </Modal>
      </AntApp>
    </ConfigProvider>
  );
}

/** The platform directory and its errors are owned by Chat Kit; only selection UI lives here. */
function PlatformChat({ descriptor, creator, platformContainer }: Omit<ActiveChatProps, 'platformId'>) {
  const { t } = useTranslation();
  const [platforms, setPlatforms] = useState<readonly TFRobotConversationPlatform[]>();
  const [selected, setSelected] = useState<number>();
  const [failed, setFailed] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<number>();
  const [attempt, setAttempt] = useState(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    let active = true;
    const abort = new AbortController();
    const client = createTFRobotPlatformClient({
      baseUrl: descriptor.httpBaseUrl,
      sessionProvider: createChatSessionProvider(descriptor.leaseId),
      fetch: createTauriChatFetch(descriptor.leaseId),
    });
    setFailed(false);
    setPlatforms(undefined);
    setSelected(undefined);
    void Promise.all([
      client.list({ signal: abort.signal, deadlineAt: getChatDeadlineAt() }),
      invoke<number | null>('chat_platform_preference', { leaseId: descriptor.leaseId }),
    ]).then(async ([result, remembered]) => {
      if (!active) return;
      if (!result.ok) throw result.error;
      const items = result.value;
      const choice = items.find((item) => item.platformId === remembered)?.platformId
        ?? (items.length === 1 ? items[0].platformId : undefined);
      if (choice !== undefined) {
        await invoke('chat_platform_preference', { leaseId: descriptor.leaseId, platformId: choice });
        if (!active) return;
      }
      setPlatforms(items);
      setSelected(choice);
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; alive.current = false; abort.abort(); client.dispose(); };
  }, [descriptor, attempt]);
  const selectPlatform = (platformId: number) => {
    setSaving(true);
    setSaveError(undefined);
    void invoke('chat_platform_preference', { leaseId: descriptor.leaseId, platformId })
      .then(() => { if (alive.current) setSelected(platformId); })
      .catch(() => { if (alive.current) setSaveError(platformId); })
      .finally(() => { if (alive.current) setSaving(false); });
  };
  if (failed) return <Alert type="error" showIcon message={t('chat.platformLoadFailed')}
    action={<Button onClick={() => setAttempt((value) => value + 1)}>{t('common.retry')}</Button>} />;
  if (!platforms) return <div className={styles.centered}><Spin /></div>;
  if (platforms.length === 0) return <Empty description={t('chat.noPlatforms')} />;
  return <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
    {platforms.length > 1 && platformContainer && createPortal(<Select aria-label={t('chat.platform')} placeholder={t('chat.selectPlatform')}
        size="large" style={{ width: 200 }} value={selected} disabled={saving} loading={saving}
        options={platforms.map((item) => ({ value: item.platformId, label: item.name }))}
        onChange={selectPlatform} />, platformContainer)}
    {saveError !== undefined && <Alert type="warning" showIcon message={t('chat.platformSaveFailed')}
      action={<Button onClick={() => selectPlatform(saveError)}>{t('common.retry')}</Button>} />}
    <div style={{ flex: 1, minHeight: 0 }}>
      {selected === undefined ? <Empty description={t('chat.selectPlatform')} />
        : <ActiveChat key={selected} descriptor={descriptor} creator={creator} platformId={selected} />}
    </div>
  </div>;
}

interface ChatSessionHostProps {
  creator: { uid: string; name: string };
  employeeId: number;
  onOpened: (employeeId: number) => void;
  onUnavailable: (employeeId: number) => void;
  platformContainer: HTMLElement | null;
}

function ChatSessionHost({ creator, employeeId, onOpened, onUnavailable, platformContainer }: ChatSessionHostProps) {
  const { t } = useTranslation();
  const [descriptor, setDescriptor] = useState<ChatSessionDescriptor | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  const [error, setError] = useState<ManagerError | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let active = true;
    let leaseId: string | null = null;
    const selectionRevision = nextSelectionRevision();
    setDescriptor(null);
    setError(null);
    void invoke<ChatSessionDescriptor>('chat_open_session', { employeeId, selectionRevision })
      .then((opened) => {
        leaseId = opened.leaseId;
        if (!active) {
          return invoke('chat_close_session', { leaseId: opened.leaseId });
        }
        setDescriptor(opened);
        onOpened(employeeId);
        void invoke('chat_remember_robot', { leaseId: opened.leaseId }).catch(() => {
          if (active) setSaveFailed(true);
          warn('chat: failed to save recent Robot preference');
        });
        return undefined;
      })
      .catch((reason: ManagerError) => {
        if (active) {
          if (['not_found', 'not_found_or_no_permission', 'forbidden', 'chat_unavailable'].includes(reason.kind)) onUnavailable(employeeId);
          else setError(reason);
        }
      });
    return () => {
      active = false;
      if (leaseId) {
        void invoke('chat_close_session', { leaseId }).catch(() => undefined);
      }
    };
  }, [attempt, employeeId, onOpened, onUnavailable]);

  if (error) {
    return (
      <Alert
        type="error"
        showIcon
        message={t('chat.sessionFailed')}
        description={managerErrorText(t, error)}
        action={<Button onClick={() => setAttempt((value) => value + 1)}>{t('common.retry')}</Button>}
      />
    );
  }
  if (!descriptor) return <div className={styles.centered}><Spin /></div>;
  return <>
    {saveFailed && <Alert type="warning" showIcon message={t('chat.rememberRobotFailed')}
      action={<Button onClick={() => {
        void invoke('chat_remember_robot', { leaseId: descriptor.leaseId })
          .then(() => setSaveFailed(false)).catch(() => setSaveFailed(true));
      }}>{t('common.retry')}</Button>} />}
    <PlatformChat descriptor={descriptor} creator={creator} platformContainer={platformContainer} />
  </>;
}

export function Chat() {
  const { t, i18n } = useTranslation();
  const { token } = theme.useToken();
  const {
    context,
    employeeResources,
    identityError,
    fetchEmployees,
    fetchEmployeesIfStale,
  } = useManagerStore();
  const scope = managerContextScope(context);
  const resource = currentEmployeeResource({ context, employeeResources });
  const employees = resource?.employees ?? EMPTY_EMPLOYEES;
  const availableEmployeeCount = employees.filter(
    (employee) => chatRobotDisabledReason(employee) === null,
  ).length;
  const hasEmployeeSnapshot = resource?.lastFetchAt != null;
  const resourceError = resource?.error ?? identityError;
  const [unavailable, setUnavailable] = useState<{ scope: string | null; ids: number[] }>({ scope: null, ids: [] });
  const handleUnavailable = useCallback((employeeId: number) => {
    setUnavailable((previous) => ({ scope, ids: [...(previous.scope === scope ? previous.ids : []), employeeId] }));
  }, [scope]);
  const [platformContainer, setPlatformContainer] = useState<HTMLDivElement | null>(null);
  const [selection, setSelection] = useState<ChatSelection | null>(null);
  const [recentEmployeeId, setRecentEmployeeId] = useState<number | null>(null);
  const [preferenceError, setPreferenceError] = useState(false);
  const [preferenceAttempt, setPreferenceAttempt] = useState(0);
  const [preferenceScope, setPreferenceScope] = useState<string | null>(null);
  const selectedEmployeeId = selection?.scope === scope ? selection.employeeId : null;
  const handleSessionOpened = useCallback((employeeId: number) => {
    setRecentEmployeeId(employeeId);
  }, []);
  const creator = useMemo(() => context.account === null ? null : ({
    uid: context.account.id,
    name: context.account.nickname || context.account.name,
  }), [context.account]);
  const chatThemeStyle: ChatThemeStyle = {
    '--chat-primary': token.colorPrimary,
    '--chat-primary-bg': token.colorPrimaryBg,
    '--chat-surface': token.colorBgContainer,
    '--chat-border': token.colorBorderSecondary,
    '--chat-text': token.colorText,
    '--chat-text-secondary': token.colorTextSecondary,
    '--chat-shadow': token.boxShadowTertiary,
  };

  useEffect(() => {
    setSelection(null);
    setRecentEmployeeId(null);
    setPreferenceScope(null);
    setPreferenceError(false);
    if (scope) {
      let active = true;
      void invoke<number | null>('chat_get_recent_robot')
        .then((employeeId) => {
          if (active) {
            setRecentEmployeeId(employeeId ?? null);
            setPreferenceScope(scope);
          }
        })
        .catch(() => {
          if (active) setPreferenceError(true);
          warn('chat: failed to load recent Robot preference');
        });
      void fetchEmployeesIfStale().catch(() => undefined);
      return () => {
        active = false;
      };
    }
    return undefined;
  }, [fetchEmployeesIfStale, scope, preferenceAttempt]);

  const orderedEmployees = useMemo(() => orderChatRobots(
    employees.filter((employee) => unavailable.scope !== scope || !unavailable.ids.includes(employee.id)),
    i18n.resolvedLanguage ?? i18n.language,
  ), [employees, i18n.language, i18n.resolvedLanguage, scope, unavailable]);
  const employeeListResolved = resource?.loading !== true
    && (hasEmployeeSnapshot || resourceError !== null);
  const selectionDecisionReady = scope !== null
    && preferenceScope === scope
    && employeeListResolved
    && resourceError == null;

  useEffect(() => {
    if (!selectionDecisionReady) return;
    const preferred = preferredChatRobotId(
      orderedEmployees,
      selectedEmployeeId,
      recentEmployeeId,
    );
    if (preferred !== selectedEmployeeId) {
      setSelection(preferred === null || scope === null ? null : {
        scope,
        employeeId: preferred,
      });
    }
  }, [orderedEmployees, recentEmployeeId, scope, selectedEmployeeId, selectionDecisionReady]);

  if (context.authState !== 'authenticated' || creator === null) {
    return (
      <div className={styles.centered} data-testid="chat">
        <Empty
          image={<LoginOutlined style={{ fontSize: 48 }} />}
          description={t('chat.signInRequired')}
        />
      </div>
    );
  }

  const options = orderedEmployees.map((employee) => {
    const reason = chatRobotDisabledReason(employee);
    return {
      value: employee.id,
      disabled: reason !== null,
      label: (
        <Space size="small">
          <span>{employee.name}</span>
          {reason && <Tag>{t(`chat.robotDisabled.${reason}`)}</Tag>}
        </Space>
      ),
    };
  });

  return (
    <div className={styles.page} data-testid="chat" style={chatThemeStyle}>
      <section className={styles.hero}>
        <div className={styles.heroIdentity}>
          <div className={styles.heroIcon} aria-hidden="true">
            <MessageOutlined />
          </div>
          <div className={styles.heroCopy}>
            <Title level={3} className={styles.heroTitle}>{t('chat.title')}</Title>
            <div className={styles.contextTags}>
              <Tag bordered={false} icon={<ApartmentOutlined />}>
                {t('chat.context', { organization: context.organization?.name ?? '' })}
              </Tag>
              {hasEmployeeSnapshot && (
                <Tag bordered={false} color={availableEmployeeCount > 0 ? 'success' : 'default'}>
                  {t('chat.availableRobots', { count: availableEmployeeCount })}
                </Tag>
              )}
            </div>
          </div>
        </div>

        <div className={styles.selectorPanel}>
          <div className={styles.selectorControls}>
            <Select<number>
              aria-label={t('chat.selectRobot')}
              className={styles.robotSelect}
              size="large"
              placeholder={t('chat.selectRobot')}
              value={selectedEmployeeId ?? undefined}
              options={options}
              loading={resource?.loading === true}
              notFoundContent={t('chat.noAvailableRobots')}
              onChange={(employeeId) => {
                if (scope !== null) {
                  setSelection({ scope, employeeId });
                }
              }}
            />
            <div ref={setPlatformContainer} className={styles.platformSelector} />
            <Tooltip title={t('common.refresh')}>
              <Button
                aria-label={t('common.refresh')}
                className={styles.refreshButton}
                icon={<ReloadOutlined />}
                loading={resource?.loading === true}
                size="large"
                onClick={() => {
                  void fetchEmployees().then(() => setUnavailable({ scope, ids: [] })).catch(() => undefined);
                }}
              />
            </Tooltip>
          </div>
        </div>
      </section>

      {preferenceError && <Alert type="warning" showIcon message={t('chat.preferenceFailed')}
        action={<Button onClick={() => setPreferenceAttempt((value) => value + 1)}>{t('common.retry')}</Button>} />}
      {resourceError && (
        <Alert
          type="error"
          showIcon
          message={t('chat.robotListFailed')}
          description={managerErrorText(t, resourceError)}
          action={(
            <Button onClick={() => { void fetchEmployees().catch(() => undefined); }}>
              {t('common.retry')}
            </Button>
          )}
        />
      )}

      <Card className={styles.workspaceCard}>
        <div className={styles.workspace}>
          {selectedEmployeeId === null && !selectionDecisionReady && !preferenceError && !resourceError ? (
            <div className={styles.centered}><Spin /></div>
          ) : selectedEmployeeId === null ? (
            <div className={styles.emptyState}>
              <div className={styles.emptyVisual} aria-hidden="true">
                <RobotOutlined />
              </div>
              <Title level={4} className={styles.emptyTitle}>{t('chat.emptyTitle')}</Title>
              <Text className={styles.emptyDescription}>{t('chat.chooseRobot')}</Text>
            </div>
          ) : (
            <ChatSessionHost
              key={`${scope}:${selectedEmployeeId}`}
              creator={creator}
              platformContainer={platformContainer}
              employeeId={selectedEmployeeId}
              onOpened={handleSessionOpened}
              onUnavailable={handleUnavailable}
            />
          )}
        </div>
      </Card>
    </div>
  );
}
