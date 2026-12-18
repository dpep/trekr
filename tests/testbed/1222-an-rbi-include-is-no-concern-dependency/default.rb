module Scoping
  module Default
    extend ActiveSupport::Concern

    module ClassMethods
      def attrs?
        super || true
      end
    end
  end
end
