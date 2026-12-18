class Plain
  module Tracking
    def title = :nested
  end

  module Meta
    def kind = :nested_meta
  end
end

Plain.class_eval do
  prepend Tracking

  class << self
    prepend Meta
  end
end
