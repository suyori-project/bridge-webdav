use super::*;

impl PlaybackService for Peer {
    unsupported_rpc!(
        list_playback_options,
        ListPlaybackOptionsRequest,
        ListPlaybackOptionsResponse
    );
    unsupported_rpc!(
        report_playback_failure,
        ReportPlaybackFailureRequest,
        ReportPlaybackFailureResponse
    );

    async fn resolve_playback<'a>(
        &'a self,
        _: RequestContext,
        r: ServiceRequest<'_, ResolvePlaybackRequest>,
    ) -> ServiceResult<impl Encodable<ResolvePlaybackResponse> + Send + use<'a>> {
        let req = r.to_owned_message();
        assert!(!req.acquire_uncached && req.acquisition_session_id.is_none());
        assert!(req.exclude_option_ids.is_empty());

        assert_eq!(req.profile_id, PROFILE);
        assert_eq!(req.preferred_option_id.as_deref(), Some("selection"));
        assert_eq!(
            req.canonical_episode_id.as_deref(),
            (req.canonical_media_id == SHOW).then_some(EP)
        );
        assert!(!req.client.supports_direct_redirect && !req.client.supports_custom_headers);
        self.opens.fetch_add(1, Ordering::Relaxed);
        let mut stream = MediaStreamDescriptor {
            session_id: "play".into(),
            container: "mp4".into(),
            size_bytes: 4_294_967_297,
            delivery_mode: DeliveryMode::DELIVERY_MODE_DIRECT_STREAM.into(),
            stream_url: self.relay_stream_url(),
            supports_byte_range: true,
            ..Default::default()
        };
        match self.mode.load(Ordering::Relaxed) {
            1 => {
                stream
                    .required_headers
                    .insert("x-private".into(), "unusable".into());
            }
            2 => {
                stream.stream_url = "file:///bad".into();
            }
            5 => {
                stream.size_bytes = 1;
            }
            6 => {
                stream.delivery_mode = DeliveryMode::DELIVERY_MODE_DIRECT_REDIRECT.into();
            }
            7 => {
                stream.stream_url = UPSTREAM_CDN.into();
            }
            8 => {
                stream.stream_url = "https://other.example.test/media/streams/ticket-play".into();
            }
            9 => {
                stream.stream_url = format!(
                    "{}/media/streams/%2e%2e/secret",
                    self.relay_origin.lock().unwrap()
                );
            }
            10 => {
                stream.stream_url = "/media/streams/ticket-play".into();
            }
            _ => {}
        }
        Ok(Response::new(ResolvePlaybackResponse {
            selected_option_id: "selection".into(),
            primary_stream: Some(stream).into(),
            ..Default::default()
        }))
    }

    async fn stop_playback_session<'a>(
        &'a self,
        _: RequestContext,
        r: ServiceRequest<'_, StopPlaybackSessionRequest>,
    ) -> ServiceResult<impl Encodable<StopPlaybackSessionResponse> + Send + use<'a>> {
        let req = r.to_owned_message();
        assert_eq!(req.profile_id, PROFILE);
        assert_eq!(req.playback_session_id, "play");
        self.revoked.lock().unwrap().insert(req.playback_session_id);
        self.stops.fetch_add(1, Ordering::Relaxed);
        Ok(Response::new(StopPlaybackSessionResponse {
            released: true,
            ..Default::default()
        }))
    }

    unsupported_rpc!(
        report_playback_progress,
        ReportPlaybackProgressRequest,
        ReportPlaybackProgressResponse
    );
    unsupported_rpc!(fetch_subtitle, FetchSubtitleRequest, FetchSubtitleResponse);
}
