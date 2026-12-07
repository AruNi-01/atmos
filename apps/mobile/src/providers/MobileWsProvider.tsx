import type { PropsWithChildren } from "react";
import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import { AppState } from "react-native";
import * as Network from "expo-network";
import { useQueryClient } from "@tanstack/react-query";
import { MobileWsClient, type MobileWsState } from "@/api/mobile-ws-client";
import { resetTerminalPaneSnapshots } from "@/api/terminal-pane-snapshots";
import { NetworkUpdateGate } from "@/api/mobile-ws-transport";
import { observeTerminalTitleUpdates } from "./terminal-title-updates";
import { useSessionStore } from "@/stores/session-store";
import { useTerminalStore } from "@/stores/terminal-store";
import { useUiStore } from "@/stores/ui-store";

type MobileWsContextValue = {
  client: MobileWsClient | null;
  state: MobileWsState;
};

const MobileWsContext = createContext<MobileWsContextValue>({
  client: null,
  state: "idle",
});

export function MobileWsProvider({ children }: PropsWithChildren) {
  const session = useSessionStore((state) => state.activeClientSession);
  const clearTerminalState = useTerminalStore((state) => state.clearAll);
  const setDisconnectedReason = useUiStore((state) => state.setDisconnectedReason);
  const [wsState, setWsState] = useState<MobileWsState>("idle");
  const previousSessionKeyRef = useRef<string | null | undefined>(undefined);

  const queryClient = useQueryClient();
  const wsUrl = session?.ws_url;
  const e2ee = session?.e2ee;
  const client = useMemo(() => {
    if (!wsUrl) return null;
    return new MobileWsClient(wsUrl, { e2ee });
  }, [e2ee, wsUrl]);

  useEffect(() => {
    const nextSessionKey = session?.ws_url ?? null;
    const previousSessionKey = previousSessionKeyRef.current;
    if (previousSessionKey !== undefined && previousSessionKey !== nextSessionKey) {
      clearTerminalState();
    }
    previousSessionKeyRef.current = nextSessionKey;
  }, [clearTerminalState, session?.ws_url]);

  useEffect(() => {
    if (!client) {
      setWsState("idle");
      setDisconnectedReason(null);
      return undefined;
    }

    const applyBanner = (nextState: MobileWsState) => {
      const alert = client.transportAlert;
      if (alert) {
        setDisconnectedReason(alert);
        return;
      }
      if (nextState === "closed" || nextState === "error") {
        const detail = client.lastFailure.trim();
        setDisconnectedReason(
          detail
            ? `Connection to Atmos Computer is unavailable. ${detail}`
            : "Connection to Atmos Computer is unavailable.",
        );
      } else if (nextState === "reconnecting") {
        setDisconnectedReason("Reconnecting to Atmos Computer.");
      } else if (nextState === "open") {
        setDisconnectedReason(null);
      }
    };

    let connected = false;
    const unsubscribe = client.subscribeState((nextState) => {
      if (connected && nextState !== "open") resetTerminalPaneSnapshots(client);
      connected = nextState === "open";
      setWsState(nextState);
      applyBanner(nextState);
    });
    const unsubscribeAlerts = client.subscribeAlerts(() => {
      applyBanner(client.state);
    });

    const networkGate = new NetworkUpdateGate();
    const pullNetwork = () => {
      const id = networkGate.nextAsync();
      void Network.getNetworkStateAsync()
        .then((state) => {
          if (!networkGate.isCurrent(id)) return;
          client.setNetworkOnline(state.isConnected !== false);
        })
        .catch(() => undefined);
    };

    client.setForeground(AppState.currentState === "active");
    pullNetwork();
    const appSub = AppState.addEventListener("change", (status) => {
      client.setForeground(status === "active");
      if (status === "active") pullNetwork();
    });
    const netSub = Network.addNetworkStateListener((state) => {
      networkGate.live();
      client.setNetworkOnline(state.isConnected !== false);
    });

    const unsubscribeTitles = observeTerminalTitleUpdates(
      client,
      queryClient,
      () => useSessionStore.getState().selectedServerId,
    );
    client.connect();
    return () => {
      appSub.remove();
      netSub.remove();
      unsubscribeTitles();
      unsubscribeAlerts();
      unsubscribe();
      resetTerminalPaneSnapshots(client);
      client.close();
    };
  }, [client, queryClient, setDisconnectedReason]);

  return (
    <MobileWsContext.Provider value={{ client, state: wsState }}>
      {children}
    </MobileWsContext.Provider>
  );
}

export function useMobileWs() {
  return useContext(MobileWsContext);
}
