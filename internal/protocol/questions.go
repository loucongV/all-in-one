package protocol

import "strings"

func ValidQuestions(questions []InputQuestion) bool {
	seen := make(map[string]bool, len(questions))
	for _, q := range questions {
		if strings.TrimSpace(q.ID) == "" || seen[q.ID] || strings.TrimSpace(q.Question) == "" {
			return false
		}
		seen[q.ID] = true
	}
	return len(questions) > 0
}

func ValidAnswers(questions []InputQuestion, answers map[string]string) bool {
	if len(questions) == 0 || len(answers) != len(questions) {
		return false
	}
	for _, q := range questions {
		if strings.TrimSpace(answers[q.ID]) == "" {
			return false
		}
	}
	return true
}
