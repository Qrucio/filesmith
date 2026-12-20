import { encodeTask, type EncodePayload, type EncodedImage } from "./pdf-encode";

interface EncodeRequest extends EncodePayload {
  id: number;
}

interface EncodeReply {
  id: number;
  result?: EncodedImage | "fallback";
  error?: string;
}

self.onmessage = async ({ data }: MessageEvent<EncodeRequest>) => {
  let reply: EncodeReply;
  try {
    const result = await encodeTask(data);
    reply = { id: data.id, result };
  } catch (error) {
    reply = { id: data.id, error: error instanceof Error ? error.message : String(error) };
  }
  self.postMessage(reply, {
    transfer: reply.result && reply.result !== "fallback" ? [reply.result.data] : [],
  });
};
