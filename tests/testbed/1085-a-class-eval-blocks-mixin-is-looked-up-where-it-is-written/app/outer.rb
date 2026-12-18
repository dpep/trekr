module Outer
  module Tracking
    def title = :outer
  end

  class Box
    module Tracking
      def title = :nested
    end
  end

  Box.class_eval do
    prepend Tracking
  end
end
