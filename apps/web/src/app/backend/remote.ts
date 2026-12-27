import { Backend, Command, Message } from '../protocol';

/** A running `dw-sound`: it owns the state and makes the sound. */
export class RemoteBackend implements Backend {
  private socket?: WebSocket;

  constructor(
    private readonly url: string,
    private readonly token: string,
  ) {}

  connect(message: (m: Message) => void, lost: (why: string) => void): Promise<void> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(this.url);
      this.socket = socket;
      // Connected only once the token is accepted, so no control is offered that would be refused.
      socket.onopen = () => this.send({ type: 'auth', token: this.token, requestId: 'auth' });
      socket.onmessage = ({ data }) => {
        const received = JSON.parse(data as string) as Message & { requestId?: unknown };
        if (received.requestId !== 'auth') message(received);
        else if (received.type === 'error') reject(new Error(received.message));
        else resolve();
      };
      socket.onerror = () => reject(new Error(`No dw-sound at ${this.url}`));
      socket.onclose = () => lost('The connection to dw-sound closed.');
    });
  }

  send(command: Command): void {
    if (this.socket?.readyState === WebSocket.OPEN) this.socket.send(JSON.stringify(command));
  }

  resume(): void {}

  close(): void {
    if (this.socket) {
      this.socket.onclose = null;
      this.socket.close();
    }
  }
}
