import { useAppData } from "../lib/appData";
import { Navigate, useNavigate } from "../router";
import { Overview } from "../screens/Overview";

export default function OverviewPlace() {
  const { report } = useAppData();
  const navigate = useNavigate();
  if (!report) return <Navigate to="/data" replace />;
  return <Overview report={report} onGoToHoldings={() => navigate("/holdings")} />;
}
