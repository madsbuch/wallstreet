import { useAppData } from "../lib/appData";
import { Navigate, useNavigate } from "../router";
import { Holdings } from "../screens/Holdings";

/** Holdings, with the holding the address names open. */
// Spec: UI-7
export function HoldingsPlace({ isin }: { isin: string | null }) {
  const { status, report, refresh } = useAppData();
  const navigate = useNavigate();
  if (!report) return <Navigate to="/data" replace />;
  return (
    <Holdings
      report={report}
      marketUpdatedAt={status.marketUpdatedAt}
      onChanged={refresh}
      openIsin={isin}
      onOpen={(next) =>
        next ? navigate("/holdings/:isin", { params: { isin: next }, replace: true }) : navigate("/holdings", { replace: true })
      }
    />
  );
}
