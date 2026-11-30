export function providerHealth(provider, deploymentCount, nowSeconds = Date.now() / 1000) {
  if (!provider.enabled) return { className: 'off', label: 'disabled' };
  if (provider.credential_configured === false) {
    return { className: 'bad', label: 'missing credential' };
  }
  if (deploymentCount === 0) return { className: 'off', label: 'no deployment' };
  const successes = Number(provider.successes || 0);
  const failures = Number(provider.failures || 0);
  const circuitOpen = Number(provider.circuit_open_until || 0) > nowSeconds;
  if (circuitOpen || (failures > 0 && failures / Math.max(successes + failures, 1) >= 0.2)) {
    return { className: 'bad', label: 'degraded' };
  }
  if (successes === 0 && Number(provider.last_discovery || 0) === 0) {
    return { className: 'off', label: 'unverified' };
  }
  return { className: 'ok', label: 'healthy' };
}
