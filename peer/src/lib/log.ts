import { invoke } from '@tauri-apps/api/core';

type LogLevel = 'error' | 'warn' | 'info' | 'debug' | 'trace';

class Log {
    public async log(level: LogLevel, message: string, data: unknown = null): Promise<void> {
        try {
            await invoke('log', {
                level,
                message,
                context: data !== null ? JSON.stringify(data) : null,
            });
        } catch (error) {
            console.error('Logging failed:', error);
        }
    }

    public error(msg: string, data?: unknown): void {
        void this.log('error', msg, data);
    }

    public warn(msg: string, data?: unknown): void {
        void this.log('warn', msg, data);
    }

    public info(msg: string, data?: unknown): void {
        void this.log('info', msg, data);
    }

    public debug(msg: string, data?: unknown): void {
        void this.log('debug', msg, data);
    }

    public trace(msg: string, data?: unknown): void {
        void this.log('trace', msg, data);
    }
}

export const logger = new Log();
