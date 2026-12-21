export type ModelTier = 'fast' | 'deep';
export type RoutingMode = 'auto' | ModelTier;
export type RoutingModel = {
  id: string;
  tier: ModelTier;
  installed: boolean;
  canRun: boolean;
};
export type RouteResult =
  | { kind: 'model'; id: string; tier: ModelTier; reason: 'matched' | 'deep-unavailable' }
  | { kind: 'unavailable'; requested: ModelTier };

/** A cheap, deterministic first pass; intentionally defaults to fast on ambiguity. */
export function requestedTier(text: string, mode: RoutingMode, needsMultiStepReasoning = false): ModelTier {
  if (mode !== 'auto') return mode;
  const t = text.normalize('NFKC').trim().toLowerCase();
  if (/^(?:(?:please|per favore)[, ]+)?(?:quick(?:ly| answer)?|in brief|short answer|risposta (?:veloce|breve)|in breve|velocemente)\b/u.test(t)) return 'fast';
  if (needsMultiStepReasoning ||
      /\b(?:think (?:carefully|this through)|in depth|step by step|analy[sz]e in detail|anali[sz]za nel dettaglio|passo per passo|ragiona a fondo|confronta nel dettaglio)\b/u.test(t)) return 'deep';
  return 'fast';
}

/** The caller supplies only this persona's configured models in preferred order. */
export function routeModel(requested: ModelTier, models: readonly RoutingModel[]): RouteResult {
  const available = (tier: ModelTier) => models.find(model => model.tier === tier && model.installed && model.canRun);
  const preferred = available(requested);
  if (preferred) return {kind:'model', id:preferred.id, tier:preferred.tier, reason:'matched'};
  if (requested === 'deep') {
    const fast = available('fast');
    if (fast) return {kind:'model', id:fast.id, tier:fast.tier, reason:'deep-unavailable'};
  }
  // Never start a heavy model just to answer something requested as quick.
  return {kind:'unavailable', requested};
}
