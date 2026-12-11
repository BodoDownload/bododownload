// bench-server is the local HTTP fixture for bench-compare.py.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

type profile struct {
	Size        int64   `json:"size"`
	Rate        float64 `json:"rate"`
	SlowRate    float64 `json:"slow_rate"`
	LateRanges  int     `json:"late_ranges"`
	LateAfterMS int64   `json:"late_after_ms"`
}

type marker struct {
	offset int64
	data   []byte
}

type memoryFixture struct {
	size    int64
	markers []marker
}

func loadMemoryFixture(path, manifest string, size int64) (*memoryFixture, error) {
	encoded, err := os.ReadFile(manifest)
	if err != nil {
		return nil, err
	}
	var offsets []int64
	if err := json.Unmarshal(encoded, &offsets); err != nil {
		return nil, err
	}
	if len(offsets) == 0 || len(offsets) > 65536 {
		return nil, errors.New("invalid number of sparse fixture markers")
	}
	source, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer source.Close()
	fixture := &memoryFixture{size: size, markers: make([]marker, 0, len(offsets))}
	previous := int64(-1)
	for _, offset := range offsets {
		if offset <= previous || offset >= size {
			return nil, errors.New("sparse fixture markers must be sorted unique file offsets")
		}
		data := make([]byte, min(4096, size-offset))
		if _, err := source.ReadAt(data, offset); err != nil {
			return nil, err
		}
		fixture.markers = append(fixture.markers, marker{offset: offset, data: data})
		previous = offset
	}
	return fixture, nil
}

func (fixture *memoryFixture) ReadAt(buffer []byte, offset int64) (int, error) {
	if offset < 0 || offset >= fixture.size {
		return 0, io.EOF
	}
	count := int(min(int64(len(buffer)), fixture.size-offset))
	end := offset + int64(count)
	clear(buffer[:count])
	first := sort.Search(len(fixture.markers), func(index int) bool {
		marker := fixture.markers[index]
		return marker.offset+int64(len(marker.data)) > offset
	})
	for _, marker := range fixture.markers[first:] {
		if marker.offset >= end {
			break
		}
		start := max(offset, marker.offset)
		stop := min(end, marker.offset+int64(len(marker.data)))
		copy(buffer[start-offset:stop-offset], marker.data[start-marker.offset:stop-marker.offset])
	}
	if count < len(buffer) {
		return count, io.EOF
	}
	return count, nil
}

type request struct {
	Start  int64 `json:"start"`
	End    int64 `json:"end"`
	Range  bool  `json:"range"`
	Slowed bool  `json:"slowed"`
}

type metrics struct {
	ActiveData   int       `json:"active_data"`
	ActiveRanges int       `json:"active_ranges"`
	PeakData     int       `json:"peak_data"`
	PeakRanges   int       `json:"peak_ranges"`
	Data         int       `json:"data"`
	Ranges       int       `json:"ranges"`
	Full         int       `json:"full"`
	Probes       int       `json:"probes"`
	Heads        int       `json:"heads"`
	Slowed       int       `json:"slowed"`
	BytesSent    int64     `json:"bytes_sent"`
	FirstDataNS  int64     `json:"first_data_unix_ns"`
	LastDataNS   int64     `json:"last_data_unix_ns"`
	Requests     []request `json:"requests"`
}

type trial struct {
	mu             sync.Mutex
	config         profile
	counts         metrics
	slowConnection string
}

func (t *trial) begin(span request, peer string) (request, float64, float64) {
	t.mu.Lock()
	defer t.mu.Unlock()
	rate := t.config.Rate
	var lateRate float64
	if span.Range && t.config.SlowRate > 0 {
		if t.config.LateRanges > 0 {
			if t.counts.Ranges < t.config.LateRanges {
				lateRate = t.config.SlowRate
			}
		} else {
			if t.slowConnection == "" {
				t.slowConnection = peer
			}
			if t.slowConnection == peer {
				rate = t.config.SlowRate
			}
		}
		span.Slowed = rate < t.config.Rate || lateRate > 0
		if span.Slowed {
			t.counts.Slowed++
		}
	}
	if len(t.counts.Requests) < 64 {
		t.counts.Requests = append(t.counts.Requests, span)
	}
	if t.counts.Data == 0 {
		t.counts.FirstDataNS = time.Now().UnixNano()
	}
	t.counts.Data++
	t.counts.ActiveData++
	t.counts.PeakData = max(t.counts.PeakData, t.counts.ActiveData)
	if span.Range {
		t.counts.Ranges++
		t.counts.ActiveRanges++
		t.counts.PeakRanges = max(t.counts.PeakRanges, t.counts.ActiveRanges)
	} else {
		t.counts.Full++
	}
	return span, rate, lateRate
}

func (t *trial) finish(span request, count int64) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.counts.ActiveData--
	if span.Range {
		t.counts.ActiveRanges--
	}
	if count > 0 {
		t.counts.BytesSent += count
		t.counts.LastDataNS = time.Now().UnixNano()
	}
}

func (t *trial) snapshot() metrics {
	t.mu.Lock()
	defer t.mu.Unlock()
	counts := t.counts
	counts.Requests = append([]request{}, counts.Requests...)
	return counts
}

func parseRange(header string, size int64) (request, error) {
	full := request{End: size}
	if header == "" {
		return full, nil
	}
	if !strings.HasPrefix(header, "bytes=") || strings.Contains(header, ",") {
		return full, errors.New("one byte range expected")
	}
	startText, endText, ok := strings.Cut(strings.TrimPrefix(header, "bytes="), "-")
	if !ok {
		return full, errors.New("invalid byte range")
	}
	if startText == "" {
		suffix, err := strconv.ParseInt(endText, 10, 64)
		if err != nil || suffix <= 0 {
			return full, errors.New("invalid suffix range")
		}
		return request{Start: max(0, size-suffix), End: size, Range: true}, nil
	}
	start, err := strconv.ParseInt(startText, 10, 64)
	if err != nil || start < 0 || start >= size {
		return full, errors.New("range starts beyond file")
	}
	end := size - 1
	if endText != "" {
		end, err = strconv.ParseInt(endText, 10, 64)
		if err != nil || end < start {
			return full, errors.New("invalid end of range")
		}
	}
	return request{Start: start, End: min(end, size-1) + 1, Range: true}, nil
}

func paceCopy(response http.ResponseWriter, source io.Reader, req *http.Request, length int64, rate, lateRate float64, lateAfter time.Duration) int64 {
	if rate == 0 {
		count, _ := io.CopyN(response, source, length)
		return count
	}

	started := time.Now()
	buffer := make([]byte, 128*1024)
	var sent int64
	for sent < length {
		count, readErr := source.Read(buffer[:min(int64(len(buffer)), length-sent)])
		if count == 0 {
			return sent
		}
		deliveredAt := float64(sent+int64(count)) / rate
		if lateRate > 0 && deliveredAt > lateAfter.Seconds() {
			deliveredAt = lateAfter.Seconds() + (deliveredAt-lateAfter.Seconds())*rate/lateRate
		}
		due := started.Add(time.Duration(deliveredAt * float64(time.Second)))
		if delay := time.Until(due); delay > 0 {
			timer := time.NewTimer(delay)
			select {
			case <-timer.C:
			case <-req.Context().Done():
				timer.Stop()
				return sent
			}
		}
		written, writeErr := response.Write(buffer[:count])
		sent += int64(written)
		if readErr != nil || writeErr != nil {
			break
		}
	}
	return sent
}

func sendFile(path string, memory *memoryFixture, t *trial, response http.ResponseWriter, req *http.Request) {
	size := t.config.Size
	etag := fmt.Sprintf("\"bododownload-benchmark-%d\"", size)
	const modified = "Mon, 01 Jun 2026 00:00:00 GMT"
	response.Header().Set("Accept-Ranges", "bytes")
	response.Header().Set("Content-Type", "application/octet-stream")
	response.Header().Set("Content-Disposition", `attachment; filename="payload.bin"`)
	response.Header().Set("ETag", etag)
	response.Header().Set("Last-Modified", modified)
	response.Header().Set("Cache-Control", "no-store")
	if req.Method == http.MethodHead {
		t.mu.Lock()
		t.counts.Heads++
		t.mu.Unlock()
		response.Header().Set("Content-Length", strconv.FormatInt(size, 10))
		return
	}
	rangeHeader := req.Header.Get("Range")
	if rule := req.Header.Get("If-Range"); rule != "" && rule != etag && rule != modified {
		rangeHeader = ""
	}
	span, err := parseRange(rangeHeader, size)
	if err != nil {
		response.Header().Set("Content-Range", fmt.Sprintf("bytes */%d", size))
		http.Error(response, err.Error(), http.StatusRequestedRangeNotSatisfiable)
		return
	}

	length := span.End - span.Start
	var source io.Reader
	if memory != nil {
		source = io.NewSectionReader(memory, span.Start, length)
	} else {
		file, err := os.Open(path)
		if err != nil {
			http.Error(response, "fixture unavailable", http.StatusInternalServerError)
			return
		}
		defer file.Close()
		if _, err := file.Seek(span.Start, io.SeekStart); err != nil {
			http.Error(response, "could not seek fixture", http.StatusInternalServerError)
			return
		}
		source = file
	}
	probe := span.Range && span.Start == 0 && length == 1
	var rate, lateRate float64
	if probe {
		t.mu.Lock()
		t.counts.Probes++
		t.mu.Unlock()
	} else {
		span, rate, lateRate = t.begin(span, req.RemoteAddr)
	}
	response.Header().Set("Content-Length", strconv.FormatInt(length, 10))
	if span.Range {
		response.Header().Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", span.Start, span.End-1, size))
		response.WriteHeader(http.StatusPartialContent)
	}
	var count int64
	if memory != nil && rate == 0 {
		// Use larger writes for the in-memory source. The wrapper keeps
		// ResponseWriter.ReadFrom from substituting its smaller buffer.
		count, _ = io.CopyBuffer(struct{ io.Writer }{response}, source, make([]byte, 256*1024))
	} else {
		lateAfter := time.Duration(t.config.LateAfterMS) * time.Millisecond
		count = paceCopy(response, source, req, length, rate, lateRate, lateAfter)
	}
	if !probe {
		// Flush buffered response bytes before marking the last network write.
		_ = http.NewResponseController(response).Flush()
		t.finish(span, count)
	}
}

func main() {
	if len(os.Args) != 3 && len(os.Args) != 4 {
		log.Fatal("usage: bench-server FIXTURE READY_FILE [SPARSE_MARKERS]")
	}
	source := os.Args[1]
	info, err := os.Stat(source)
	if err != nil {
		log.Fatal(err)
	}
	var memory *memoryFixture
	if len(os.Args) == 4 {
		memory, err = loadMemoryFixture(source, os.Args[3], info.Size())
		if err != nil {
			log.Fatal(err)
		}
	}
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		log.Fatal(err)
	}
	defer listener.Close()
	mux := http.NewServeMux()
	var trials sync.Map
	mux.HandleFunc("POST /register/{id}", func(response http.ResponseWriter, req *http.Request) {
		var p profile
		body := http.MaxBytesReader(response, req.Body, 1024)
		if err := json.NewDecoder(body).Decode(&p); err != nil || p.Size <= 0 || p.Size > info.Size() || p.Rate < 0 || p.SlowRate < 0 {
			http.Error(response, "invalid trial profile", http.StatusBadRequest)
			return
		}
		if p.LateRanges < 0 || p.LateAfterMS < 0 || (p.LateRanges > 0 && (p.LateAfterMS == 0 || p.SlowRate <= 0 || p.SlowRate >= p.Rate)) {
			http.Error(response, "invalid delayed slowdown", http.StatusBadRequest)
			return
		}
		if _, exists := trials.LoadOrStore(req.PathValue("id"), &trial{config: p}); exists {
			http.Error(response, "trial already exists", http.StatusConflict)
			return
		}
		response.WriteHeader(http.StatusNoContent)
	})
	mux.HandleFunc("GET /stats/{id}", func(response http.ResponseWriter, req *http.Request) {
		value, ok := trials.Load(req.PathValue("id"))
		if !ok {
			http.NotFound(response, req)
			return
		}
		response.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(response).Encode(value.(*trial).snapshot())
	})
	mux.HandleFunc("GET /run/{id}/payload.bin", func(response http.ResponseWriter, req *http.Request) {
		value, ok := trials.Load(req.PathValue("id"))
		if !ok {
			http.NotFound(response, req)
			return
		}
		sendFile(source, memory, value.(*trial), response, req)
	})

	if err := os.WriteFile(os.Args[2], []byte(listener.Addr().String()), 0600); err != nil {
		log.Fatal(err)
	}
	server := http.Server{Handler: mux, ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 20 * time.Second}
	log.Fatal(server.Serve(listener))
}
