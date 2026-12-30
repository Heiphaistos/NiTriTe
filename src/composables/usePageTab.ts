import { ref, watch, type Ref } from "vue";
import { useRoute } from "vue-router";

/** Onglet demandé par l'adresse (`?tab=…`), s'il existe sur la page. */
export function tabFromQuery<T extends string>(query: unknown, allowed: readonly T[]): T | null {
  return typeof query === "string" && (allowed as readonly string[]).includes(query) ? (query as T) : null;
}

/**
 * Onglet actif d'une page, ouvrable directement par `?tab=…` (recherche Ctrl+K, missions),
 * y compris quand la page est déjà affichée. `onLink` charge les données de l'onglet
 * quand on y arrive par un lien plutôt que par un clic.
 */
export function usePageTab<T extends string>(allowed: readonly T[], fallback: T, onLink?: (tab: T) => void): Ref<T> {
  const route = useRoute();
  const path = route?.path;
  const first = tabFromQuery(route?.query?.tab, allowed);
  const tab = ref(first ?? fallback) as Ref<T>;
  if (first && onLink) queueMicrotask(() => onLink(first));
  watch(() => route?.query?.tab, (q) => {
    if (route?.path !== path) return;
    const next = tabFromQuery(q, allowed);
    if (next && next !== tab.value) {
      tab.value = next;
      onLink?.(next);
    }
  });
  return tab;
}
