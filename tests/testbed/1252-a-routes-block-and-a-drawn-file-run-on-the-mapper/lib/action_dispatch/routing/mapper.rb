module ActionDispatch
  module Routing
    class Mapper
      module HttpHelpers
        def get(*args, &block); end
        def post(*args, &block); end
      end

      module Scoping
        def scope(*args)
          yield
        end

        def constraints(constraints = {}, &block)
          scope(constraints: constraints, &block)
        end
      end

      module Resources
        def resources(*resources, &block)
          yield if block
        end

        def member
          yield
        end

        def namespace(path, options = {})
          scope(path) { yield }
        end

        def draw(name); end
      end

      include HttpHelpers
      include Scoping
      include Resources

      def initialize(set)
        @set = set
      end
    end
  end
end
