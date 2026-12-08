import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useChatClient, type ConversationWorkspaceBinding } from '@turingfocus/chat-kit';

let lastWriteRevision = 0;
type RestorePhase = 'idle' | 'restoring' | 'empty' | 'read-error' | 'list-error' | 'load-error';

function nextWriteRevision() {
  lastWriteRevision = Math.max(lastWriteRevision + 1, Date.now() * 1000);
  return lastWriteRevision;
}

/** Persist committed selections, never pending clicks or superseded load results. */
export function useChatRestoration(workspace: ConversationWorkspaceBinding, leaseId?: string, platformId?: number) {
  const controller = workspace.controller;
  const client = useChatClient();
  const epoch = useRef(0);
  const [phase, setPhase] = useState<RestorePhase>('idle');
  const [saveFailed, setSaveFailed] = useState(false);
  const retryOpen = useRef<(() => void) | undefined>(undefined);
  const retrySave = useRef<(() => void) | undefined>(undefined);

  useEffect(() => {
    setSaveFailed(false);
    if (!controller || !leaseId) return;
    let active = true;
    let lastId: string | undefined;
    let revision = 0;
    const persistSelection = () => {
      const snapshot = controller.getSnapshot();
      if (snapshot.selectionStatus !== 'ready' || !snapshot.selectedConversationId
        || snapshot.selectedConversationId === lastId) return;
      // Chat Kit can select cached history before the server confirms the conversation.
      const cache = client.getCacheState();
      if (cache.conversationId === snapshot.selectedConversationId && cache.status !== 'ready') return;
      lastId = snapshot.selectedConversationId;
      const conversationId = lastId;
      const writeRevision = nextWriteRevision();
      revision = writeRevision;
      const save = () => {
        void invoke('chat_remember_conversation', { leaseId, platformId, conversationId, revision: writeRevision })
          .then(() => {
            if (active && revision === writeRevision) { retrySave.current = undefined; setSaveFailed(false); }
          })
          .catch(() => {
            if (active && revision === writeRevision) { retrySave.current = save; setSaveFailed(true); }
          });
      };
      retrySave.current = undefined;
      setSaveFailed(false);
      save();
    };
    const selection = controller.subscribe(persistSelection);
    const cache = client.subscribeCacheState(persistSelection);
    return () => {
      active = false;
      retrySave.current = undefined;
      selection.dispose();
      cache.dispose();
    };
  }, [client, controller, leaseId, platformId]);

  useEffect(() => {
    if (!controller || !leaseId) { setPhase('idle'); return; }
    const operation = ++epoch.current;
    let active = true;
    const current = () => active && epoch.current === operation && !controller.disposed;
    const unavailable = new Set<string>();
    const run = (failure: RestorePhase, action: () => Promise<void>) => {
      if (!current()) return;
      retryOpen.current = undefined;
      setPhase('restoring');
      void action().catch(() => {
        if (!current()) return;
        retryOpen.current = () => run(failure, action);
        setPhase(failure);
      });
    };
    const select = async (id: string, onUnavailable: () => void) => {
      const result = await controller.selectConversation(id);
      if (!current()) return;
      if (result.ok) {
        setPhase('idle');
        return;
      }
      const { code, diagnostic } = result.error;
      // Only the history response can confirm that this conversation is unavailable.
      if (diagnostic?.phase !== 'response' || !diagnostic.path?.endsWith('/messages')
        || (code !== 'not-found' && code !== 'authorization')) {
        throw result.error;
      }
      unavailable.add(id);
      onUnavailable();
    };
    const selectFromList = async () => {
      // Traverse server pagination only after an explicit unavailable response; no timed probing.
      for (;;) {
        const snapshot = controller.getSnapshot();
        const conversation = snapshot.conversations.find(({ id }) => !unavailable.has(id));
        if (conversation) {
          run('load-error', () => select(conversation.id, () => run('list-error', selectFromList)));
          return;
        }
        if (!snapshot.nextCursor) { setPhase('empty'); return; }
        const more = await controller.loadMore();
        if (!current()) return;
        if (!more?.ok) throw new Error('Conversation list could not be loaded');
      }
    };
    const loadList = async () => {
      const list = await controller.refresh();
      if (!current()) return;
      if (!list.ok) throw list.error;
      await selectFromList();
    };
    run('read-error', async () => {
      const id = await invoke<string | null>('chat_get_recent_conversation', { leaseId, platformId });
      if (id) run('load-error', () => select(id, () => run('list-error', loadList)));
      else run('list-error', loadList);
    });
    return () => { active = false; retryOpen.current = undefined; };
  }, [controller, leaseId, platformId]);

  const manualSelection = useCallback(() => {
    ++epoch.current;
    retryOpen.current = undefined;
    setPhase('idle');
  }, []);
  const retryRestore = useCallback(() => retryOpen.current?.(), []);
  const retrySavePosition = useCallback(() => retrySave.current?.(), []);
  return { phase, saveFailed, retryRestore, retrySavePosition, manualSelection };
}
