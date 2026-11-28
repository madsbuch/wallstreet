import { HoldingsPlace } from "../../components/HoldingsPlace";
import { useParams } from "../../router";

export default function HoldingPlace() {
  const { isin } = useParams("/holdings/:isin");
  return <HoldingsPlace isin={isin} />;
}
