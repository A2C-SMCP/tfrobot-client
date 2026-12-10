import { invoke } from '@tauri-apps/api/core';
import { compactChatZhCN } from '@turingfocus/chat-ui-antd';
import { info } from '@/utils/logger';
import { createTauriChatFetch } from './chatTransport';
export { createTauriChatFetch } from './chatTransport';
import {
  createTFRobotChatClientFactory,
  type ChatClientFactory,
  type ChatError,
  type ChatUiLabelOverrides,
  type SessionInvalidation,
  type SessionProvider,
  type TFRobotSession,
} from '@turingfocus/chat-kit';

export interface ChatSessionDescriptor {
  leaseId: string;
  employeeId: number;
  robotName: string;
  httpBaseUrl: string;
  socketNamespaceUrl: string;
  socketPath: string;
}

interface ChatSessionCredential {
  token: string;
  expiresAt: number;
}

export interface ChatMessageCreator {
  uid: string;
  name: string;
}

const REQUEST_TIMEOUT_MS = 15_000;

export const CURRENT_SERVER_PROFILE = Object.freeze({
  kind: 'current-server' as const,
  rebase: Object.freeze({
    deadlineMs: 10_000,
    maxItems: 500,
    maxPages: 10,
    pageSize: 50,
  }),
});

export const getChatDeadlineAt = (): number => Date.now() + REQUEST_TIMEOUT_MS;

interface CreateChatFactoryOptions {
  descriptor: ChatSessionDescriptor;
  messageCreator: ChatMessageCreator;
  platformId?: number;
  onDiagnostic: (error: ChatError) => void;
  onUnhandledError: (error: unknown) => void;
}

export function createChatSessionProvider(leaseId: string): SessionProvider<TFRobotSession> {
  return {
    async getSession() {
      const credential = await invoke<ChatSessionCredential>('chat_get_session_token', { leaseId });
      return { kind: 'bearer', token: credential.token };
    },
    async onSessionInvalid(_invalidation: SessionInvalidation) {
      await invoke('chat_invalidate_session', { leaseId });
    },
  };
}

export function createClientChatFactory({
  descriptor,
  messageCreator,
  platformId,
  onDiagnostic,
  onUnhandledError,
}: CreateChatFactoryOptions): ChatClientFactory {
  const sessionProvider = createChatSessionProvider(descriptor.leaseId);

  return createTFRobotChatClientFactory({
    baseUrl: descriptor.httpBaseUrl,
    conversationContract: 'json-v2',
    platformId,
    socketNamespaceUrl: descriptor.socketNamespaceUrl,
    socketPath: descriptor.socketPath,
    serverProfile: CURRENT_SERVER_PROFILE,
    sessionProvider,
    messageCreatorProvider: () => messageCreator,
    fetch: createTauriChatFetch(descriptor.leaseId),
    onDiagnostic,
    onLifecycleDiagnostic: (diagnostic) => {
      // Chat Kit supplies sanitized lifecycle metadata, without credentials or payloads.
      void info(`chat: lifecycle ${JSON.stringify({
        leaseId: descriptor.leaseId,
        employeeId: descriptor.employeeId,
        ...diagnostic,
      })}`).catch(() => undefined);
    },
    onUnhandledError,
    getDisposeOptions: () => ({ deadlineAt: getChatDeadlineAt() }),
  });
}

export function chatUiLabels(t: (key: string, options?: { id: string }) => string, language = 'en'): ChatUiLabelOverrides {
  const label = (key: string) => t(`chat.workspace.${key}`);
  const errorCauses: Record<ChatError['code'], string> = {
    'authentication': label('errorSummary.causes.authentication'),
    'authorization': label('errorSummary.causes.authorization'),
    'conflict': label('errorSummary.causes.conflict'),
    'network': label('errorSummary.causes.network'),
    'not-found': label('errorSummary.causes.not-found'),
    'server': label('errorSummary.causes.server'),
    'timeout': label('errorSummary.causes.timeout'),
    'unknown': label('errorSummary.causes.unknown'),
    'unsupported': label('errorSummary.causes.unsupported'),
    'validation': label('errorSummary.causes.validation'),
  };
  const operations = ['sendText', 'sendMessage', 'interrupt', 'answerInteraction', 'uploadAttachment', 'loadConversation', 'loadHistory', 'subscribe', 'cacheStorage'];
  const failureTitles = new Map([
    ['robot.acquisition.config_absent', 'failureConfigMissing'],
    ['robot.acquisition.build_failed', 'failureBuild'],
    ['robot.acquisition.dependency_permanent', 'failureDependency'],
    ['robot.acquisition.id_mismatch', 'failureIdentity'],
  ]);
  const hostLabels: ChatUiLabelOverrides = {
    formatConversationFailureTitle: (code) => {
      const key = code && failureTitles.get(code);
      return key ? label(key) : undefined;
    },
    formatInteractionConversationTitle: (id, title) =>
      title?.trim() || t('chat.workspace.interactionConversationTitle', { id }),
    expandIntermediateMessage: label('expandIntermediateMessage'),
    collapseIntermediateMessage: label('collapseIntermediateMessage'),
    interactionQueueLabel: label('interactionQueueLabel'),
    interactionQueueTitle: label('interactionQueueTitle'),
    interactionQueueEmpty: label('interactionQueueEmpty'),
    interactionQueueActivate: label('interactionQueueActivate'),
    interactionOtherOption: label('interactionOtherOption'),
    interactionFreeTextPlaceholder: label('interactionFreeTextPlaceholder'),
    interactionRemaining: label('interactionRemaining'),
    interactionDisconnected: label('interactionDisconnected'),
    interactionAwaitingSnapshot: label('interactionAwaitingSnapshot'),
    interactionAckTimeout: label('interactionAckTimeout'),
    interactionAckTimeoutDescription: label('interactionAckTimeoutDescription'),
    interactionSubmittingNotice: label('interactionSubmittingNotice'),
    interactionAccepted: label('interactionAccepted'),
    interactionResponseFailed: label('interactionResponseFailed'),
    interactionFromColleague: label('interactionFromColleague'),
    interactionCurrentUser: label('interactionCurrentUser'),
    interactionYou: label('interactionYou'),
    interactionColleague: label('interactionColleague'),
    interactionRobotPrefix: label('interactionRobotPrefix'),
    interactionHistoryTitle: label('interactionHistoryTitle'),
    interactionHistoryAsk: label('interactionHistoryAsk'),
    interactionHistoryAnswer: label('interactionHistoryAnswer'),
    interactionHistoryAnsweredBy: label('interactionHistoryAnsweredBy'),
    interactionHistoryAnsweredAt: label('interactionHistoryAnsweredAt'),
    interactionHistoryError: label('interactionHistoryError'),
    runStatusUnavailable: label('runStatusUnavailable'),

    formatChatError: (error) => {
      // Only translated allowlisted fields enter the summary. Raw messages,
      // details and arbitrary operation names remain outside the display path.
      const operation = error.diagnostic?.operation ?? '';
      const name = label(`errorSummary.operations.${operations.includes(operation) ? operation : 'unknown'}`);
      const cause = errorCauses[error.code] ?? errorCauses.unknown;
      const impact = label(error.diagnostic?.outcome === 'unknown'
        ? 'errorSummary.unknownOutcome' : 'errorSummary.failed');
      return `${name}: ${cause} ${impact}`;
    },
    conversationFailureTitle: label('conversationFailureTitle'),
    failureHistory: label('failureHistory'),
    failureUploadsPending: label('failureUploadsPending'),
    failureRealtime: label('failureRealtime'),
    failureOriginalMessage: label('failureOriginalMessage'),
    restoreFailureDraft: label('restoreFailureDraft'),
    overwriteFailureDraftTitle: label('overwriteFailureDraftTitle'),
    overwriteFailureDraftDescription: label('overwriteFailureDraftDescription'),
    overwriteFailureDraftConfirm: label('overwriteFailureDraftConfirm'),
    expandFailure: label('expandFailure'),
    unconfirmedMessages: label('unconfirmedMessages'),
    unconfirmedDescription: label('unconfirmedDescription'),
    outgoingMessages: label('outgoingMessages'),
    outgoingSending: label('outgoingSending'),
    outgoingAccepted: label('outgoingAccepted'),
    outgoingFailed: label('outgoingFailed'),
    outgoingUnknown: label('outgoingUnknown'),
    outgoingAttachments: label('outgoingAttachments'),
    dismissOutgoing: label('dismissOutgoing'),
    composerEnterHint: label('composerEnterHint'),
    composerCtrlEnterHint: label('composerCtrlEnterHint'),
    diagnostics: label('diagnostics'),
    copyDiagnostic: label('copyDiagnostic'),
    diagnosticCopied: label('diagnosticCopied'),
    diagnosticCopyFailed: label('diagnosticCopyFailed'),
    diagnosticDetails: label('diagnosticDetails'),
    noDiagnostics: label('noDiagnostics'),
    activeFaults: label('activeFaults'),
    signInAgain: label('signInAgain'),
    recoveredComplete: label('recoveredComplete'),
    recoveredBestEffort: label('recoveredBestEffort'),
    cacheSyncing: label('cacheSyncing'),
    cacheStale: label('cacheStale'),
    cacheSyncFailed: label('cacheSyncFailed'),
    cacheAttachmentUnavailable: label('cacheAttachmentUnavailable'),
    cacheStorageFailed: label('cacheStorageFailed'),
    resource: {
      'screenshot': label('resource.screenshot'),
      'generatedFile': label('resource.generatedFile'),
      'fileTitle': label('resource.fileTitle'),
      'image': label('resource.image'),
      'audio': label('resource.audio'),
      'video': label('resource.video'),
      'loading': label('resource.loading'),
      'retry': label('resource.retry'),
      'open': label('resource.open'),
      'download': label('resource.download'),
      'opening': label('resource.opening'),
      'downloading': label('resource.downloading'),
      'unauthorized': label('resource.unauthorized'),
      'network': label('resource.network'),
      'not-found': label('resource.not-found'),
      'expired': label('resource.expired'),
      'unsupported': label('resource.unsupported'),
      'cancelled': label('resource.cancelled'),
      'unknown': label('resource.unknown'),
    },
    attach: label('attach'),
    pastedTextTitle: label('pastedTextTitle'),
    removeAttachment: label('removeAttachment'),
    removeLongText: label('removeLongText'),
    retryUpload: label('retryUpload'),
    askUserCancel: label('askUserCancel'),
    askUserChatAboutThis: label('askUserChatAboutThis'),
    askUserLabel: label('askUserLabel'),
    askUserRequired: label('askUserRequired'),
    askUserSubmit: label('askUserSubmit'),
    askUserSubmitting: label('askUserSubmitting'),
    askUserUnavailable: label('askUserUnavailable'),
    capabilityUnavailableDescription: label('capabilityUnavailableDescription'),
    capabilityUnavailableTitle: label('capabilityUnavailableTitle'),
    composerLabel: label('composerLabel'),
    composerPlaceholder: label('composerPlaceholder'),
    conversationListLabel: label('conversationListLabel'),
    historyConversations: label('historyConversations'),
    loadingHistoryConversations: label('loadingHistoryConversations'),
    newConversation: label('newConversation'),
    noHistoryConversations: label('noHistoryConversations'),
    createConversation: label('createConversation'),
    createConversationConfirm: label('createConversationConfirm'),
    createConversationTitleLabel: label('createConversationTitleLabel'),
    createConversationTitlePlaceholder: label('createConversationTitlePlaceholder'),
    deleteConversation: label('deleteConversation'),
    deleteConversationCancel: label('deleteConversationCancel'),
    deleteConversationConfirm: label('deleteConversationConfirm'),
    deleteConversationPrompt: label('deleteConversationPrompt'),
    disconnectedDescription: label('disconnectedDescription'),
    disconnectedTitle: label('disconnectedTitle'),
    emptyDescription: label('emptyDescription'),
    emptyTitle: label('emptyTitle'),
    errorDescription: label('errorDescription'),
    errorTitle: label('errorTitle'),
    loadingDescription: label('loadingDescription'),
    loadingTitle: label('loadingTitle'),
    emptyTimeline: label('emptyTimeline'),
    eventDetailClose: label('eventDetailClose'),
    eventDetailEmpty: label('eventDetailEmpty'),
    eventDetailModeAuto: label('eventDetailModeAuto'),
    eventDetailModeLabel: label('eventDetailModeLabel'),
    eventDetailModeModal: label('eventDetailModeModal'),
    eventDetailModeSplit: label('eventDetailModeSplit'),
    eventDetailSplitHandleLabel: label('eventDetailSplitHandleLabel'),
    eventDetailTitle: label('eventDetailTitle'),
    interrupt: label('interrupt'),
    interruptUnavailable: label('interruptUnavailable'),
    interrupting: label('interrupting'),
    jumpToLatest: label('jumpToLatest'),
    loadMoreConversations: label('loadMoreConversations'),
    renameConversation: label('renameConversation'),
    renameConversationConfirm: label('renameConversationConfirm'),
    newMessages: label('newMessages'),
    noConversations: label('noConversations'),
    openEventDetail: label('openEventDetail'),
    retry: label('retry'),
    runStatusLabel: label('runStatusLabel'),
    send: label('send'),
    sending: label('sending'),
    textSendingUnavailable: label('textSendingUnavailable'),
    timelineLabel: label('timelineLabel'),
    lifecycleStatus: {
      'connecting': label('lifecycle.connecting'),
      'joining': label('lifecycle.joining'),
      'active': label('lifecycle.active'),
      'reconnecting': label('lifecycle.reconnecting'),
      'recovering': label('lifecycle.recovering'),
      'auth-required': label('lifecycle.auth-required'),
      'offline': label('lifecycle.offline'),
      'subscription-failed': label('lifecycle.subscription-failed'),
      degraded: label('lifecycleDegraded'),
    },
  };
  return {
    ...hostLabels,
    ...(language.startsWith('zh') ? compactChatZhCN : {}),
    // Native diagnostics and resource failures retain the host's safe summaries.
    formatChatError: hostLabels.formatChatError,
    resource: hostLabels.resource,
  };
}
