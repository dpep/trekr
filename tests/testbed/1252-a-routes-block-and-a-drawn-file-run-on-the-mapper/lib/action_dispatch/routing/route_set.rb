module ActionDispatch
  module Routing
    class RouteSet
      def draw(&block)
        eval_block(block)
      end

      def append(&block); end

      def route_for(name, *args); end

      def eval_block(block)
        mapper = Mapper.new(self)
        mapper.instance_exec(&block)
      end
    end
  end
end
