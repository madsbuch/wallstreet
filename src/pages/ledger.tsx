import { useAppData } from "../lib/appData";
import { Navigate } from "../router";
import { Transactions } from "../screens/Transactions";

export default function LedgerPlace() {
  const { report, version } = useAppData();
  if (!report) return <Navigate to="/data" replace />;
  return <Transactions depots={report.account.depots} version={version} />;
}
