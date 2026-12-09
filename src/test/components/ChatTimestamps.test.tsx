import { createServer } from 'node:http';
import { Server } from 'socket.io';
import { ChatProvider, createTFRobotChatClient } from '@turingfocus/chat-kit';
import { expect, it } from 'vitest';
import { CompactChatWorkspace } from '@/components/Chat';
import { chatUiLabels } from '@/components/Chat/chatBridge';
import i18n from '@/i18n';
import { fireEvent, render, screen, within } from '../helpers/render';

// Derive the expected wall clock from native Date, independently of the host formatter.
// Run with TZ=Asia/Shanghai and TZ=America/New_York to cover rollover and DST.
function localTimestamp(timestamp: number): string {
  const date = new Date(timestamp);
  const pad = (value: number) => String(value).padStart(2, '0');
  const offset = -date.getTimezoneOffset();
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} `
    + `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())} `
    + `${offset < 0 ? '-' : '+'}${pad(Math.floor(Math.abs(offset) / 60))}:${pad(Math.abs(offset) % 60)}`;
}

it.each(['2026-12-02T20:52:55Z', '2026-07-02T20:52:55Z'])(
  'renders message, event and detail times in the system timezone for %s',
  async (instant) => {
    await i18n.changeLanguage('en');
    const timestamp = Date.parse(instant);
    const full = localTimestamp(timestamp);
    const server = createServer((request, response) => {
      const path = new URL(request.url!, 'http://fixture').pathname;
      const data = path.endsWith('/status') ? { working: false, task_id: null }
        : path.endsWith('/messages') ? {
          messages: [{ msgId: 'message-1', conversationId: 42, createTimestamp: timestamp,
            msgType: 'text', role: 'assistant', content: 'Timezone fixture message' }],
          events: [{ eventId: 'event-1', conversationId: 42, createTimestamp: timestamp,
            eventScene: 'Chain', status: 'success', content: 'Timezone fixture event', exception: null }],
          cursor: null,
        } : { conversations: [{ conversationId: 42, title: 'Fixture' }], cursor: null };
      response.writeHead(200, { 'Content-Type': 'application/json' });
      response.end(JSON.stringify({ code: 200, message: 'Success', data }));
    });
    const sockets = new Server(server, { transports: ['websocket'] });
    sockets.of('/chat').on('connection', (socket) => socket.on('join_conversation', (_data, ack) => ack()));
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const origin = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
    const client = createTFRobotChatClient({
      baseUrl: origin, socketNamespaceUrl: `${origin}/chat`, platformId: 1,
      conversationContract: 'json-v2', serverProfile: { kind: 'current-server' },
      sessionProvider: { getSession: () => ({ kind: 'bearer', token: 'test-session-credential' }) },
      messageCreatorProvider: () => ({ uid: 'user', name: 'User' }),
    });
    const view = render(<ChatProvider client={client}>
      <CompactChatWorkspace labels={chatUiLabels((key) => i18n.t(key))} />
    </ChatProvider>);
    try {
      await screen.findByText('Timezone fixture message', {}, { timeout: 5000 });
      const message = screen.getByRole('group', { name: 'assistant' });
      expect(within(message).getByTitle(full)).toHaveAttribute('datetime', new Date(timestamp).toISOString());
      expect(screen.getAllByTitle(full)).toHaveLength(2);
      fireEvent.click(screen.getByRole('button', { name: /Open event details:/ }));
      const dialog = await screen.findByRole('dialog', { name: 'Event details' });
      expect(within(dialog).getByTitle(full)).toHaveTextContent(full);
    } finally {
      view.unmount();
      await client.dispose({ deadlineAt: Date.now() + 5000 });
      server.closeAllConnections();
      await new Promise<void>((resolve) => sockets.close(() => resolve()));
    }
  }, 15_000,
);
