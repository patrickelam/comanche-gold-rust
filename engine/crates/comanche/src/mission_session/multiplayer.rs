use super::*;

/// Position of one fixed input quantum inside its presented-frame batch.
pub(super) struct PresentedQuantum {
    pub(super) total: u32,
    pub(super) final_quantum: bool,
}

impl MissionSession {
    /// Install the number of fixed quanta in the next presented-frame batch.
    /// Input visibility is measured from the first fresh input sample in that
    /// batch so catch-up quanta cannot rewrite it to a lower latency.
    pub(super) fn begin_presented_quanta_schedule(&mut self, quanta: u32) {
        self.presented_quanta_total = quanta.max(1);
        self.presented_quanta_index = 0;
        self.mp_input_visible_start = None;
    }

    /// Advance the presented-batch cursor and describe this quantum's position.
    pub(super) fn advance_presented_quantum(&mut self) -> PresentedQuantum {
        let total = self.presented_quanta_total.max(1);
        let index = self.presented_quanta_index.min(total - 1);
        let final_quantum = index + 1 >= total;
        self.presented_quanta_index = (index + 1) % total;
        PresentedQuantum {
            total,
            final_quantum,
        }
    }

    /// Publish at most one packed input generation, immediately predicting the
    /// same record locally. Exactly-once input backlog state is retired only
    /// after the server accepts the publication.
    pub(super) fn publish_and_predict_input(
        &mut self,
        publish_job: Option<([u8; 8], bool)>,
        environment: &crate::prediction::PredictionEnvironment<'_>,
        input_predict_start: std::time::Instant,
        advance_start: std::time::Instant,
    ) -> bool {
        let outcome = with_mp_session(&mut self.active_mp_session, |net_session| {
            let mut published = false;
            if let Some((bytes, _)) = &publish_job {
                match net_session.publish_input(*bytes) {
                    Ok(Some((seq, record, edge))) => {
                        published = true;
                        let prediction_start = std::time::Instant::now();
                        net_session.predictor.push_input_with_edge(
                            seq,
                            record,
                            edge,
                            environment,
                        );
                        cg_shell::frame_diag::record_stage(
                            cg_shell::frame_diag::STAGE_FLIGHT_PREDICT,
                            prediction_start.elapsed(),
                        );
                    }
                    Ok(None) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(published)
        });
        let advance_elapsed = advance_start.elapsed();
        match outcome {
            Some(Ok(published)) => {
                if published {
                    self.mp_input_backlog.edges.clear();
                    if publish_job.is_some_and(|(_, queued)| queued) {
                        self.mp_input_backlog.commands.pop_front();
                    }
                }
                // Presentation diagnostics - publication and
                // prediction cost, ownship correction magnitude, and
                // input-to-rendered-frame latency, flushed to the
                // netplay log every 120 frames.
                let correction = with_mp_session(
                    &mut self.active_mp_session,
                    |net_session| {
                        net_session
                            .last_reconcile
                            .map(|report| report.correction_distance)
                            .unwrap_or(0)
                    },
                )
                .unwrap_or_default();
                self.mp_diag_frames += 1;
                self.mp_diag_advance_micros += advance_elapsed.as_micros();
                self.mp_diag_advance_max_micros = self
                    .mp_diag_advance_max_micros
                    .max(advance_elapsed.as_micros());
                self.mp_diag_corr_max = self.mp_diag_corr_max.max(correction);
                if published && self.mp_input_visible_start.is_none() {
                    self.mp_input_visible_start = Some(advance_start);
                }
            }
            Some(Err(error)) => {
                return self.fail_network(error);
            }
            None => {}
        }
        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_INPUT_PREDICT,
            input_predict_start.elapsed(),
        );
        true
    }

    /// Poll ingress, service queued replication inside the presented
    /// quantum's budget, record the correlated diagnostics, and rebuild the
    /// presentation snapshot from the newest coherent replica state.
    pub(super) fn service_network_and_view(
        &mut self,
        environment: &crate::prediction::PredictionEnvironment<'_>,
        presented_total: u32,
    ) -> bool {
        match with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session.poll_network_report()
        }) {
            Some(Ok(poll_report)) => Self::record_poll_diagnostics(poll_report),
            Some(Err(error)) => return self.fail_network(error),
            None => {}
        }

        let pre_service_queues = with_mp_session(
            &mut self.active_mp_session,
            |net_session| net_session.client.queue_metrics(),
        )
        .unwrap_or_default();
        Self::record_ingress_queue_diagnostics(pre_service_queues);

        let serviced = with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session.service_budgeted_for_quanta(environment, presented_total)
        });
        let service_report = match serviced {
            Some(Ok(report)) => report,
            Some(Err(error)) => return self.fail_network(error),
            None => net_client::ServiceReport::default(),
        };
        self.record_service_diagnostics(&service_report);

        // Significant-correction attribution trace: sparse lines
        // written immediately rather than aggregated into the
        // periodic DIAG flush, because event-level flags only make
        // sense at the exact quantum the correction was measured.
        let correction_lines = with_mp_session(&mut self.active_mp_session, |net_session| {
            std::mem::take(&mut net_session.correction_trace)
        })
        .unwrap_or_default();
        for line in correction_lines {
            netplay_log(&line);
        }
        for event in &service_report.events {
            match event.kind {
                cg_netproto::event_kind::LIFECYCLE_ALLOCATED => {
                    cg_shell::frame_diag::note_transition("lifecycle_allocated")
                }
                cg_netproto::event_kind::LIFECYCLE_RETIRED => {
                    cg_shell::frame_diag::note_transition("lifecycle_retired")
                }
                cg_netproto::event_kind::PLAYER_RESPAWN => {
                    cg_shell::frame_diag::note_transition("player_respawn")
                }
                cg_netproto::event_kind::OBJECT_DEATH => {
                    cg_shell::frame_diag::note_transition("object_death")
                }
                _ => {}
            }
        }
        self.rebuild_mission_view(&service_report);
        true
    }

    /// Rebuild the typed presentation snapshot from the replica/predictor after
    /// one service pass. Static mission configuration still comes from the
    /// unstepped startup sim; authority state comes only from the replica.
    fn rebuild_mission_view(&mut self, service_report: &net_client::ServiceReport) {
        let presentation_events =
            crate::world_view::presentation_events_from_wire(&service_report.events);
        // Static mission configuration comes from the immutable mission
        // config captured at construction - the unstepped startup sim is
        // never a live-state source in thin-client mode.
        let player_waypoints = self.mission_config.player_waypoints.clone();
        let capture_radius = self.mission_config.waypoint_capture_radius;
        let hover_hold_assist = self.mission_config.hover_hold_assist;
        let enhanced_rockets = self.mission_config.enhanced_rockets;
        let vehicle = self.mission_config.vehicle;
        let player_theater = self.mission_config.player_theater;
        let view_start = std::time::Instant::now();
        self.mp_mission_view = with_mp_session(
            &mut self.active_mp_session,
            |net_session| {
                crate::world_view::mission_view_from_replica(
                    &net_session.replica,
                    &net_session.predictor,
                    net_session.local_lane as u8,
                    player_waypoints,
                    capture_radius,
                    hover_hold_assist,
                    enhanced_rockets,
                    vehicle,
                    player_theater,
                    presentation_events,
                )
            },
        )
        .map(std::rc::Rc::new);
        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_MISSION_VIEW,
            view_start.elapsed(),
        );
    }

    /// Flush the interactive diagnostics window to the netplay log.
    pub(super) fn flush_frame_diagnostics(&mut self) {
        if self.mp_diag_frames < 120 {
            return;
        }
        let local_lane = with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session.local_lane
        })
        .unwrap_or_default();
        // `mp_diag_advance_micros` measures the whole publish/advance call
        // once per processed quantum, including quanta that publish no input.
        let advance_call_us_avg =
            self.mp_diag_advance_micros / u128::from(self.mp_diag_frames.max(1));
        let input_us_avg = if self.mp_diag_input_visible_count > 0 {
            self.mp_diag_input_visible_micros / u128::from(self.mp_diag_input_visible_count)
        } else {
            0
        };
        let frame_interval_us_avg = if self.mp_diag_frame_interval_count > 0 {
            self.mp_diag_frame_interval_micros / u128::from(self.mp_diag_frame_interval_count)
        } else {
            0
        };
        netplay_log(&format!(
            "DIAG lane={} frames={} advance_call_us_avg={} advance_call_us_max={} render_us_avg={} corr_max={} input_visible_us_avg={} input_visible_us_max={} input_visible_samples={} frame_interval_us_avg={} frame_interval_us_max={} frame_interval_over_25ms={}",
            local_lane,
            self.mp_diag_frames,
            advance_call_us_avg,
            self.mp_diag_advance_max_micros,
            self.mp_diag_render_micros / u128::from(self.mp_diag_frames.max(1)),
            self.mp_diag_corr_max,
            input_us_avg,
            self.mp_diag_input_visible_max_micros,
            self.mp_diag_input_visible_count,
            frame_interval_us_avg,
            self.mp_diag_frame_interval_max_micros,
            self.mp_diag_frame_interval_over_25ms,
        ));
        self.mp_diag_frames = 0;
        self.mp_diag_advance_micros = 0;
        self.mp_diag_advance_max_micros = 0;
        self.mp_diag_render_micros = 0;
        self.mp_diag_corr_max = 0;
        self.mp_diag_input_visible_micros = 0;
        self.mp_diag_input_visible_max_micros = 0;
        self.mp_diag_input_visible_count = 0;
        self.mp_diag_frame_interval_micros = 0;
        self.mp_diag_frame_interval_max_micros = 0;
        self.mp_diag_frame_interval_count = 0;
        self.mp_diag_frame_interval_over_25ms = 0;
    }

    /// Copy roster display names in sim-lane order for debrief ranking rows.
    pub(super) fn copy_roster_names(&mut self) {
        let names = with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session
                .slot_lanes
                .iter()
                .map(|slot| {
                    net_session
                        .roster
                        .iter()
                        .find(|entry| entry.slot == *slot)
                        .map(|entry| entry.name.clone())
                        .unwrap_or_else(|| format!("PILOT {}", u32::from(*slot) + 1))
                })
                .collect::<Vec<_>>()
        });
        if let Some(names) = names {
            self.mp_roster_names = names;
        }
    }

    /// Tick weather from the authoritative replicated view when available, with
    /// the mission-config wind as the pre-baseline fallback.
    pub(super) fn tick_weather(&mut self) {
        let (weather_wind_x, weather_wind_z) = self
            .mp_mission_view
            .as_ref()
            .map(|view| (view.wind.vector_x, view.wind.vector_z))
            .unwrap_or((
                self.mission_config.wind.vector_x,
                self.mission_config.wind.vector_z,
            ));
        self.weather.tick(weather_wind_x, weather_wind_z);
    }

    /// Record presented-frame completion diagnostics shared by the networked
    /// network window: render cost, input-to-framebuffer latency, and cadence.
    pub(super) fn record_presented_frame_complete(&mut self) {
        self.mp_diag_render_micros += self.last_render_timing.total.as_micros();
        let frame_complete = std::time::Instant::now();
        if let Some(input_start) = self.mp_input_visible_start.take() {
            let elapsed = input_start.elapsed().as_micros();
            cg_shell::frame_diag::set_metric("input_to_framebuffer_us", elapsed as i64);
            self.mp_diag_input_visible_micros += elapsed;
            self.mp_diag_input_visible_max_micros =
                self.mp_diag_input_visible_max_micros.max(elapsed);
            self.mp_diag_input_visible_count += 1;
        }
        if let Some(previous_complete) = self.mp_last_frame_complete.replace(frame_complete) {
            let interval = frame_complete.duration_since(previous_complete).as_micros();
            self.mp_diag_frame_interval_micros += interval;
            self.mp_diag_frame_interval_max_micros =
                self.mp_diag_frame_interval_max_micros.max(interval);
            self.mp_diag_frame_interval_count += 1;
            self.mp_diag_frame_interval_over_25ms += u64::from(interval > 25_000);
        }
    }

    fn record_poll_diagnostics(report: net_client::NetworkPollReport) {
        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_UDP_RECEIVE,
            std::time::Duration::from_micros(report.udp_micros),
        );
        cg_shell::frame_diag::record_stage(
            cg_shell::frame_diag::STAGE_TCP_POLL,
            std::time::Duration::from_micros(report.tcp_micros),
        );
        for (name, value) in [
            ("udp_packets", i64::from(report.udp_packets)),
            ("udp_bytes", i64::from(report.udp_bytes)),
            ("tcp_frames", i64::from(report.tcp_frames)),
            ("tcp_bytes", i64::from(report.tcp_bytes)),
            (
                "udp_world_datagrams_deferred",
                i64::from(report.udp_world_deferred),
            ),
            (
                "udp_world_datagram_bytes",
                i64::from(report.udp_world_bytes),
            ),
            (
                "udp_input_ack_packets",
                i64::from(report.udp_input_ack_packets),
            ),
            ("udp_input_ack_bytes", i64::from(report.udp_input_ack_bytes)),
        ] {
            cg_shell::frame_diag::record_metric(name, value);
        }
        if report.udp_read_budget_exhausted {
            cg_shell::frame_diag::record_metric("udp_read_budget_exhausted", 1);
            cg_shell::frame_diag::note_transition("udp_read_budget");
        }
    }

    fn record_ingress_queue_diagnostics(queues: net_client::QueueMetrics) {
        cg_shell::frame_diag::set_metric(
            "network_ingress_backlog",
            (queues.raw_len + queues.decoded_len) as i64,
        );
        cg_shell::frame_diag::set_metric(
            "network_ingress_oldest_backlog_us",
            queues.raw_oldest_age_us.max(queues.decoded_oldest_age_us) as i64,
        );
    }

    fn record_service_diagnostics(&mut self, report: &net_client::ServiceReport) {
        for (stage, micros) in [
            (
                cg_shell::frame_diag::STAGE_BASELINE_DECODE,
                report.baseline_decode.micros,
            ),
            (
                cg_shell::frame_diag::STAGE_DELTA_DECODE,
                report.delta_decode.micros,
            ),
            (
                cg_shell::frame_diag::STAGE_BASELINE_APPLY,
                report.baseline_apply_micros,
            ),
            (
                cg_shell::frame_diag::STAGE_DELTA_APPLY,
                report.delta_apply_micros,
            ),
            (cg_shell::frame_diag::STAGE_REBASE, report.rebase_micros),
        ] {
            cg_shell::frame_diag::record_stage(stage, std::time::Duration::from_micros(micros));
        }
        for (name, value) in [
            (
                "delta_packets_processed",
                i64::from(report.deltas_processed),
            ),
            ("delta_packets_applied", i64::from(report.deltas_applied)),
            ("delta_bytes_applied", i64::from(report.delta_bytes_applied)),
            (
                "coherent_delta_packets",
                i64::from(report.coherent_delta_packets),
            ),
            (
                "coherent_delta_bytes",
                i64::from(report.coherent_delta_bytes),
            ),
            (
                "ordnance_priority_delta_packets",
                i64::from(report.ordnance_priority_delta_packets),
            ),
            (
                "ordnance_priority_delta_bytes",
                i64::from(report.ordnance_priority_delta_bytes),
            ),
            (
                "lane_priority_delta_packets",
                i64::from(report.lane_priority_delta_packets),
            ),
            (
                "lane_priority_delta_bytes",
                i64::from(report.lane_priority_delta_bytes),
            ),
            (
                "continuation_delta_packets",
                i64::from(report.continuation_delta_packets),
            ),
            (
                "continuation_delta_bytes",
                i64::from(report.continuation_delta_bytes),
            ),
            ("baselines_applied", i64::from(report.baselines_applied)),
            (
                "network_budget_exhausted",
                i64::from(report.budget_exhausted),
            ),
        ] {
            cg_shell::frame_diag::record_metric(name, value);
        }
        cg_shell::frame_diag::set_metric(
            "network_backlog",
            (report.queues.raw_len + report.queues.decoded_len) as i64,
        );
        cg_shell::frame_diag::set_metric(
            "network_oldest_backlog_us",
            report
                .queues
                .raw_oldest_age_us
                .max(report.queues.decoded_oldest_age_us) as i64,
        );
        cg_shell::frame_diag::set_metric(
            "baseline_payload_backlog",
            report.queues.baseline_payload_len as i64,
        );
        cg_shell::frame_diag::set_metric(
            "baseline_payload_oldest_us",
            report.queues.baseline_payload_oldest_age_us as i64,
        );
        cg_shell::frame_diag::set_metric(
            "baseline_decoder_active",
            i64::from(report.queues.baseline_decoder_active),
        );
        cg_shell::frame_diag::set_metric(
            "baseline_decoded_backlog",
            report.queues.decoded_baseline_len as i64,
        );
        let transport_diag = with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session.client.transport_diagnostics
        })
        .unwrap_or_default();
        cg_shell::frame_diag::set_metric(
            "raw_queue_drops_total",
            transport_diag.udp_raw_queue_drops as i64,
        );
        cg_shell::frame_diag::set_metric(
            "decoded_queue_drops_total",
            transport_diag.delta_queue_drops as i64,
        );
        cg_shell::frame_diag::set_metric(
            "event_packet_drops_total",
            transport_diag.world_event_packet_drops as i64,
        );
        cg_shell::frame_diag::set_metric(
            "baseline_queue_drops_total",
            transport_diag.baseline_queue_drops as i64,
        );
        cg_shell::frame_diag::set_metric("server_update_tick", report.newest_server_tick as i64);
        for (name, value) in [
            ("remote_interp_quanta", report.remote_interp_quanta as i64),
            ("remote_extrap_quanta", report.remote_extrap_quanta as i64),
            ("remote_hold_quanta", report.remote_hold_quanta as i64),
        ] {
            cg_shell::frame_diag::record_metric(name, value);
        }
        let visual_error = with_mp_session(&mut self.active_mp_session, |net_session| {
            net_session.predictor.visual_error()
        })
        .unwrap_or_default();
        let visual_error_pos = {
            let x = i64::from(visual_error.x);
            let z = i64::from(visual_error.z);
            let alt = i64::from(visual_error.alt);
            ((x * x + z * z + alt * alt) as f64).sqrt() as i64
        };
        cg_shell::frame_diag::set_metric("visual_correction_pos", visual_error_pos);
        cg_shell::frame_diag::set_metric("visual_correction_pitch", i64::from(visual_error.pitch));
        cg_shell::frame_diag::set_metric("visual_correction_yaw", i64::from(visual_error.yaw));
        cg_shell::frame_diag::set_metric("visual_correction_roll", i64::from(visual_error.roll));
        if let Some(reconciliation) = report.reconciliation {
            cg_shell::frame_diag::set_metric("correction_pos", reconciliation.correction_distance);
            cg_shell::frame_diag::set_metric(
                "correction_angle_max",
                i64::from(reconciliation.correction_angle_max),
            );
            cg_shell::frame_diag::set_metric(
                "correction_pitch",
                i64::from(reconciliation.correction_pitch),
            );
            cg_shell::frame_diag::set_metric(
                "correction_yaw",
                i64::from(reconciliation.correction_yaw),
            );
            cg_shell::frame_diag::set_metric(
                "correction_roll",
                i64::from(reconciliation.correction_roll),
            );
            if reconciliation.snapped {
                cg_shell::frame_diag::note_transition("prediction_snap");
            }
        }
        if report.baselines_applied != 0 {
            cg_shell::frame_diag::note_transition("baseline_applied");
        }
        if report.baseline_decode.budget_exhausted || report.delta_decode.budget_exhausted {
            cg_shell::frame_diag::note_transition("network_decode_budget");
        }
        if report.budget_exhausted {
            cg_shell::frame_diag::note_transition("network_budget");
        }
        if report.resync_requested {
            cg_shell::frame_diag::note_transition("resync_requested");
        } else if report.resync_pending {
            cg_shell::frame_diag::note_transition("resync_pending");
        }
    }

    fn fail_network(&mut self, error: String) -> bool {
        eprintln!("netplay: {error}");
        netplay_log(&format!("NETERR {error}"));
        with_mp_session(&mut self.active_mp_session, |net_session| net_session.disconnect());
        false
    }
}
