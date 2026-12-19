export const BOUNDARY_PROXY_URL_KEY = 'BOUNDARY_PROXY_URL';

export interface ProxyEnvVarConfig {
  visible: boolean;
  url: string;
}

let config: ProxyEnvVarConfig = { visible: false, url: '' };

export function configureProxyEnvVar(next: Partial<ProxyEnvVarConfig>): void {
  config = { ...config, ...next };
}

export function getProxyEnvVarConfig(): ProxyEnvVarConfig {
  return config;
}
