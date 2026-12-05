export interface PaymentOption {
  scheme: string;
  network: string;
  asset: string;
  amount: string;
  payTo: string;
  maxTimeoutSeconds: number;
  extra: { binding: string; quoteId: string; epoch: number; expiresAt: number; publisherId: string };
}

export interface PaymentRequired {
  x402Version: 2;
  resource: { url: string; mimeType: string };
  accepts: PaymentOption[];
}

export interface PaymentResponse {
  success: true;
  network: 'hedera:testnet';
  commitmentId: string;
  transaction: string;
  extra: {
    binding: 'bajillion-v1';
    epoch: number;
    receiptB64: string;
    acknowledgementB64: string;
    cumulativeAmount: string;
  };
}

export interface SignPaymentInput {
  agentId: string;
  accepted: PaymentOption;
  paymentRequired: PaymentRequired;
  url: string;
}

export interface SignedPayment {
  requestB64: string;
  idempotencyKey?: string;
}

export interface PaidFetchResult {
  response: Response;
  body: Uint8Array;
  receipt: PaymentResponse | null;
  paymentRequired: PaymentRequired | null;
}

export function parsePaymentRequired(headerValue: string | null): PaymentRequired;
export function parsePaymentResponse(headerValue: string | null): PaymentResponse;
export function createBajillionClient(options: {
  gatewayUrl: string | URL;
  agentId: string;
  signPayment: (input: SignPaymentInput) => SignedPayment | Promise<SignedPayment>;
}): { fetchWithPayment(path: string): Promise<PaidFetchResult> };

export function fetchAndVerifyDaBundle(
  gatewayUrl: string | URL, epochOrHash: number | string,
): Promise<{ da_hash: string; body: Record<string, unknown> }>;
