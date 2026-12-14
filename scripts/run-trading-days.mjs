import { runTradingDaysSmoke } from "./run-with-deadline.mjs";

try {
  await runTradingDaysSmoke(process.argv.slice(2));
} catch (error) {
  console.error(error);
  process.exit(1);
}
