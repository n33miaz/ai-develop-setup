//! Closing sessions: the `session.close` command, the automatic retries and the release of a
//! session that ended or whose stream broke.

use super::{ApiError, Retry, Service};
use crate::events::Closing;
use crate::queue::TaskOutcome;
use ads_ptyhost::wire::{ErrorCode, SessionId, SessionParams};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::Instant;

impl Service {
    pub(super) async fn close(
        &mut self,
        params: SessionParams,
        deadline: Instant,
    ) -> Result<(), ApiError> {
        let id = params.session_id.clone();
        let session = self
            .sessions
            .get_mut(id.as_str())
            .ok_or(ApiError::Invalid)?;
        if session.released && (session.invalidated || session.self_released) {
            return Ok(());
        }
        // Uma sessão encerrada segue no host com a vaga e possíveis filhos vivos até o fechamento.
        if session.closing || session.released {
            return Err(ApiError::Invalid);
        }
        session.closing = true;
        let host = self.host.commands();
        let result = self.wait_host(host.close(params), deadline).await;
        let session = self
            .sessions
            .get_mut(id.as_str())
            .ok_or(ApiError::Invalid)?;
        session.closing = false;
        if result.is_ok() || result == Err(ApiError::Host(ErrorCode::UnknownSession)) {
            // Nenhuma tentativa antiga sobrevive à liberação: um id reaberto nunca recebe trabalho velho.
            self.retries.retain(|r| r.id != id);
            let mut log = self.log.lock().await;
            if session.failed_open {
                self.sessions.remove(id.as_str());
                log.remove(id.as_str());
                return result.map(|_| ());
            }
            if result.is_err() && !session.ended && !session.invalidated {
                // O host não conhece a sessão: nenhum outro evento vai encerrar o stream na interface.
                session.ended = true;
                // Só falha com a sequência esgotada; a vaga é devolvida mesmo assim.
                let _ = log.append(
                    id.as_str(),
                    "ended",
                    json!({"session_id": id.as_str(), "reason": "error", "exit_code": null}),
                    None,
                );
                if let Some(run) = self.queue_runs.remove(id.as_str()) {
                    self.ended_runs.push_back((run, TaskOutcome::Failed));
                }
            }
            if session.invalidated {
                log.invalidate(id.as_str(), Closing::Closed);
            }
            session.released = true;
            // The close may be confirmed before the host reports the end: settle the run now.
            if let Some(run) = self.queue_runs.remove(id.as_str()) {
                self.ended_runs.push_back((run, TaskOutcome::Failed));
            }
            self.released.push_back(id);
            if self.released.len() > self.config.max_sessions
                && let Some(expired) = self.released.pop_front()
            {
                self.sessions.remove(expired.as_str());
                log.retire(expired.as_str());
            }
        }
        result.map(|_| ())
    }
    /// Repete, com limite, o fechamento automático de sessão invalidada ou de `open` que falhou.
    pub(super) async fn retry_close(&mut self) -> Result<(), ApiError> {
        let Some(index) = (0..self.retries.len()).min_by_key(|i| self.retries[*i].due) else {
            return Ok(());
        };
        let Some(mut retry) = self.retries.remove(index) else {
            return Ok(());
        };
        // Só a mesma instância da sessão, ainda no host, recebe a tentativa.
        if !self
            .sessions
            .get(retry.id.as_str())
            .is_some_and(|s| s.generation == retry.generation && !s.released)
        {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
        // Enquanto a tentativa está fora da fila, um novo agendamento da mesma geração a reconhece.
        self.in_flight = Some((retry.id.clone(), retry.generation));
        #[cfg(test)]
        let injected = self.during_attempt.and_then(|during| during(self));
        #[cfg(not(test))]
        let injected: Option<ApiError> = None;
        let outcome = match injected {
            Some(error) => Err(error),
            None => {
                self.hooks.automatic_closes.fetch_add(1, Ordering::AcqRel);
                self.close(
                    SessionParams {
                        session_id: retry.id.clone(),
                    },
                    deadline,
                )
                .await
            }
        };
        self.in_flight = None;
        match outcome {
            // Liberada, já fechada pelo cliente ou podada: nada mais a fazer.
            Ok(()) | Err(ApiError::Invalid | ApiError::Host(ErrorCode::UnknownSession)) => {
                if let Some(session) = self.sessions.get_mut(retry.id.as_str())
                    && session.generation == retry.generation
                    && session.released
                    && !session.invalidated
                {
                    session.self_released = true;
                }
                return Ok(());
            }
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            // Fechar de novo é seguro: se o pedido sem resposta chegou, o host responde UnknownSession.
            Err(ApiError::HostTimeout) => {
                if let Some(session) = self.sessions.get_mut(retry.id.as_str()) {
                    session.closing = false;
                }
            }
            Err(_) => (),
        }
        retry.attempts += 1;
        if retry.attempts < self.config.close_retries {
            eprintln!("ads-daemon: automatic session close failed; retrying");
            retry.due = Instant::now() + Duration::from_millis(self.config.close_retry_ms);
            self.retries.push_back(retry);
        } else {
            eprintln!("ads-daemon: automatic session close failed; session.close is required");
            // Uma sessão que só terminou guarda o stream inteiro; o `session.close` do cliente segue aceito.
            if self
                .sessions
                .get(retry.id.as_str())
                .is_some_and(|s| s.invalidated)
            {
                self.log
                    .lock()
                    .await
                    .invalidate(retry.id.as_str(), Closing::Failed);
            }
        }
        Ok(())
    }
    /// Uma sessão que terminou sozinha devolve a vaga pela mesma fila do fechamento automático.
    /// Vale também com um `session.close` em andamento: se o host o recusar, a tentativa já está na fila;
    /// se confirmar, o fechamento descarta a tentativa.
    pub(super) fn release_ended(&mut self, id: &SessionId) {
        if let Some(session) = self.sessions.get(id.as_str())
            && !session.released
            && !session.invalidated
        {
            let generation = session.generation;
            self.schedule_close(id, generation);
        }
    }
    /// Uma entrada por geração, na fila ou em execução: a tentativa existente mantém saldo e prazo.
    pub(super) fn schedule_close(&mut self, id: &SessionId, generation: u64) {
        let running = self
            .in_flight
            .as_ref()
            .is_some_and(|(r, g)| r == id && *g == generation);
        if !running
            && !self
                .retries
                .iter()
                .any(|r| r.id == *id && r.generation == generation)
        {
            self.retries.push_back(Retry {
                id: id.clone(),
                generation,
                attempts: 0,
                due: Instant::now(),
            });
        }
    }
    pub(super) async fn invalidate(&mut self, id: SessionId) {
        if let Some(session) = self.sessions.get_mut(id.as_str())
            && !session.invalidated
        {
            session.invalidated = true;
            // A broken stream hides how the task ended: it is recorded as failed.
            if let Some(run) = self.queue_runs.remove(id.as_str()) {
                self.ended_runs.push_back((run, TaskOutcome::Failed));
            }
            // A invalidação pode ocorrer enquanto o daemon espera outra resposta do host.
            let closing = if session.released {
                Closing::Closed
            } else {
                let generation = session.generation;
                self.schedule_close(&id, generation);
                Closing::Pending
            };
            self.log.lock().await.invalidate(id.as_str(), closing);
        }
    }
}
