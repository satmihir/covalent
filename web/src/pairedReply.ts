import type { Message } from "./api";

/** Find the reply paired with this send, even if the POST snapshot has newer rows. */
export function pairedReply<T extends Pick<Message, "id" | "role" | "chat_id">>(
  messages: readonly T[], chatId: string, requestId: string,
): T | undefined {
  const index = messages.findIndex((m) => m.id === requestId && m.role === "user" && m.chat_id === chatId);
  const reply = index < 0 ? undefined : messages[index + 1];
  return reply?.role === "assistant" && reply.chat_id === chatId ? reply : undefined;
}
